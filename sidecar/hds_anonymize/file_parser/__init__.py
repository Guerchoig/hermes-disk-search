"""
Парсеры файлов для извлечения текста
Поддерживаемые форматы: DOCX, XLSX, XML (MS Project)

Пакет (V2-35/V2-36, `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md`):
`models` — ParsedContent и версия маркера, `cells` — ячейки XLSX,
`docx_xml` — метаданные/комментарии/колонтитулы DOCX и XML,
`images` — картинки и их возврат. Здесь — FileParser и FileAssembler.
"""
import io
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Optional

from docx import Document
from docx.oxml.ns import qn
from docx.table import Table
from docx.text.paragraph import Paragraph
from openpyxl import load_workbook

from ..settings import logger

from .models import ANON_MARKER, ANON_MARKER_PREFIX, PARSER_VERSION, ParsedContent
from .cells import (
    _fmt_cell_value,
    _normalize_line,
    _restore_cell_value,
    _rows_to_markdown,
    _xlsx_cell_text,
)
from .docx_xml import (
    REMOVE_HF_IMAGES,
    _comments_element,
    _docx_hf_objects,
    _drop_orphan_media,
    _emit_nested_cell_paras,
    _p_element_text,
    _resolve_nested_cell,
    _scrub_docx_metadata,
    _scrub_hyperlink_targets,
    _scrub_people_xml,
    _set_paragraph_text,
    _strip_hf_images,
    _table_to_markdown_deep,
    _txbx_para_elements,
    read_anon_marker,
)
from .images import (
    image_map,
    image_map_for_path,
    restore_doc_props,
    restore_docx_images,
    restore_images,
    restore_xlsx_images,
    strip_body_images,
)

# Публичная поверхность пакета: по этим именам импортируют handlers.py и
# sidecar/tests (`__all__` — не для `import *`, а чтобы реэкспорты не потерялись).
__all__ = [
    "ANON_MARKER",
    "ANON_MARKER_PREFIX",
    "PARSER_VERSION",
    "ParsedContent",
    "FileParser",
    "FileAssembler",
    "read_anon_marker",
    "image_map",
    "image_map_for_path",
    "strip_body_images",
    "restore_doc_props",
    "restore_docx_images",
    "restore_xlsx_images",
    "restore_images",
]
class FileParser:
    """Парсер файлов различных форматов"""
    
    SUPPORTED_EXTENSIONS = {".docx", ".xlsx", ".xml", ".txt", ".md"}
    
    @classmethod
    def is_supported(cls, filename: str) -> bool:
        """Проверить, поддерживается ли формат файла"""
        ext = Path(filename).suffix.lower()
        return ext in cls.SUPPORTED_EXTENSIONS
    
    @classmethod
    def get_content_type(cls, filename: str) -> str:
        """Определить тип контента по расширению"""
        ext = Path(filename).suffix.lower()
        content_types = {
            ".docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ".xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ".xml": "application/xml",
            ".txt": "text/plain",
            ".md": "text/markdown",
        }
        return content_types.get(ext, "application/octet-stream")
    
    async def parse(self, content: bytes, filename: str) -> ParsedContent:
        """
        Распарсить содержимое файла
        
        Args:
            content: Бинарное содержимое файла
            filename: Имя файла (для определения формата)
        
        Returns:
            ParsedContent с извлечённым текстом и структурой
        """
        ext = Path(filename).suffix.lower()
        
        if ext == ".docx":
            return self._parse_docx(content)
        elif ext == ".xlsx":
            return self._parse_xlsx(content)
        elif ext == ".xml":
            return self._parse_xml(content)
        elif ext in (".txt", ".md"):
            return self._parse_text(content)
        else:
            raise ValueError(f"Неподдерживаемый формат файла: {ext}")
    
    def _parse_docx(self, content: bytes) -> ParsedContent:
        """Парсинг DOCX файлов с сохранением структуры абзацев и таблиц.

        Каждый абзац тела документа и каждый абзац ячейки таблицы дают
        ровно одну строку текста (сегмент); координаты сегментов
        сохраняются в structure["segments"] для обратной сборки.
        """
        doc = Document(io.BytesIO(content))

        segments = []
        structure = {"paragraphs": [], "tables": [], "segments": []}

        # Извлекаем параграфы тела документа
        for i, para in enumerate(doc.paragraphs):
            text = _normalize_line(_p_element_text(para._p))
            if text:
                segments.append(text)
                structure["segments"].append({"kind": "para", "para": i})
                structure["paragraphs"].append({
                    "index": i,
                    "text": text,
                    "style": para.style.name if para.style else None
                })

        # Извлекаем таблицы: каждый абзац ячейки — отдельный сегмент
        # (текст ячейки может состоять из нескольких абзацев)
        for table_idx, table in enumerate(doc.tables):
            table_data = []
            for row_idx, row in enumerate(table.rows):
                row_data = []
                for cell_idx, cell in enumerate(row.cells):
                    cell_paras = []
                    for para_idx, para in enumerate(cell.paragraphs):
                        text = _normalize_line(_p_element_text(para._p))
                        if text:
                            segments.append(text)
                            structure["segments"].append({
                                "kind": "cell_para",
                                "table": table_idx,
                                "row": row_idx,
                                "cell": cell_idx,
                                "para": para_idx
                            })
                            cell_paras.append(text)
                    row_data.append("\n".join(cell_paras))
                table_data.append(row_data)
            structure["tables"].append({
                "table_index": table_idx,
                "data": table_data
            })

        # Вложенные таблицы (w:tbl внутри ячеек): doc.tables видит только
        # таблицы верхнего уровня тела, cell.paragraphs не спускается во
        # вложенные — титульные листы («УТВЕРЖДАЮ» с ООО «Газпром нефтехим
        # Салават» и подписантами) оставались неанонимизированными
        # (багрепорт 2026-09-08).
        for t_idx, table in enumerate(doc.tables):
            for r_idx, row in enumerate(table.rows):
                for c_idx, cell in enumerate(row.cells):
                    _emit_nested_cell_paras(
                        cell, [[t_idx, r_idx, c_idx]],
                        "nested_cell_para", None, segments, structure)

        # Колонтитулы: абзацы и ячейки таблиц каждой уникальной части
        structure["headers_footers"] = []
        for hf in _docx_hf_objects(doc):
            pn = str(hf.part.partname)
            title = Path(pn).name  # например header1.xml
            entry = {
                "part": pn,
                "title": title,
                "label": "Верхний колонтитул" if "header" in title.lower()
                         else "Нижний колонтитул",
                "paras": [],
            }
            for i, para in enumerate(hf.paragraphs):
                text = _normalize_line(_p_element_text(para._p))
                if text:
                    segments.append(text)
                    structure["segments"].append(
                        {"kind": "hf_para", "part": pn, "para": i})
                    entry["paras"].append(text)
            for ti, table in enumerate(hf.tables):
                for ri, row in enumerate(table.rows):
                    for ci, cell in enumerate(row.cells):
                        for pi, para in enumerate(cell.paragraphs):
                            text = _normalize_line(_p_element_text(para._p))
                            if text:
                                segments.append(text)
                                structure["segments"].append({
                                    "kind": "hf_cell_para",
                                    "part": pn,
                                    "table": ti, "row": ri,
                                    "cell": ci, "para": pi,
                                })
                                entry["paras"].append(text)
                        _emit_nested_cell_paras(
                            cell, [[ti, ri, ci]],
                            "nested_hf_cell_para", pn,
                            segments, structure, entry["paras"])
            if entry["paras"]:
                structure["headers_footers"].append(entry)

        # Текстовые фигуры (w:txbxContent): тело документа и колонтитулы.
        # Дубли в mc:Choice/mc:Fallback дают отдельные сегменты — замена
        # согласована, т.к. маппинг value->token глобальный по сессии.
        structure["textboxes"] = []
        hosts = [("document", doc.element)]
        for hf in _docx_hf_objects(doc):
            hosts.append((str(hf.part.partname), hf.part.element))
        for host_name, host_root in hosts:
            for k, p_elements in enumerate(_txbx_para_elements(host_root)):
                shape_entry = {"host": host_name, "index": k, "paras": []}
                for j, p_el in enumerate(p_elements):
                    text = _normalize_line(_p_element_text(p_el))
                    if text:
                        segments.append(text)
                        structure["segments"].append({
                            "kind": "txbx_para",
                            "host": host_name,
                            "txbx": k, "para": j,
                        })
                        shape_entry["paras"].append(text)
                if shape_entry["paras"]:
                    structure["textboxes"].append(shape_entry)

        # Комментарии (word/comments.xml): ни текст, ни авторы комментариев
        # не попадают ни в тело, ни в python-docx-абзацы — раньше они
        # неанонимизированными уходили в облако (багрепорт 2026-09-08:
        # автор Sasha, текст комментария с ФИО). Автор — атрибут w:author:
        # добавляем его отдельным сегментом, чтобы NER увидел значение, а
        # сборка записала токен обратно в атрибут.
        structure["comments"] = []
        comments_root = _comments_element(doc)
        if comments_root is not None:
            for c_idx, c_el in enumerate(comments_root.findall(qn("w:comment"))):
                entry = {"index": c_idx, "author": None, "paras": []}
                author = (c_el.get(qn("w:author")) or "").strip()
                if author:
                    segments.append(author)
                    structure["segments"].append(
                        {"kind": "comment_author", "comment": c_idx})
                    entry["author"] = author
                for p_idx, p_el in enumerate(c_el.findall(qn("w:p"))):
                    text = _normalize_line(_p_element_text(p_el))
                    if text:
                        segments.append(text)
                        structure["segments"].append({
                            "kind": "comment_para",
                            "comment": c_idx, "para": p_idx,
                        })
                        entry["paras"].append(text)
                if entry["author"] or entry["paras"]:
                    structure["comments"].append(entry)

        # Markdown-представление с таблицами (для review и облака):
        # абзацы и таблицы в порядке документа, таблицы -> markdown-таблицы
        # (включая вложенные); затем блоки колонтитулов, фигур и комментариев
        markdown_parts = []
        for child in doc.element.body.iterchildren():
            if child.tag == qn("w:p"):
                text = _normalize_line(_p_element_text(child))
                if text:
                    markdown_parts.append(text)
            elif child.tag == qn("w:tbl"):
                table = Table(child, doc)
                markdown_parts.append(_table_to_markdown_deep(table))

        extra_md = []
        for entry in structure["headers_footers"]:
            extra_md.append(
                f"**[{entry['label']} {entry['title']}]**\n"
                + "\n".join(entry["paras"]))
        for entry in structure["textboxes"]:
            extra_md.append(
                f"**[Фигура {entry['index']} ({entry['host']})]**\n"
                + "\n".join(entry["paras"]))
        for entry in structure["comments"]:
            lines = [f"**[Комментарий {entry['index'] + 1}]**"]
            if entry["author"]:
                lines.append(f"Автор: {entry['author']}")
            lines.extend(entry["paras"])
            extra_md.append("\n".join(lines))
        if extra_md:
            markdown_parts.extend(extra_md)

        markdown = "\n\n".join(p for p in markdown_parts if p)

        return ParsedContent(
            text="\n".join(segments),
            structure=structure,
            metadata={
                "format": "docx",
                "paragraphs_count": len(doc.paragraphs),
                "tables_count": len(doc.tables),
                "headers_footers_count": len(structure["headers_footers"]),
                "textboxes_count": len(structure["textboxes"]),
                "comments_count": len(structure["comments"]),
            },
            markdown=markdown,
        )

    def _parse_xlsx(self, content: bytes) -> ParsedContent:
        """Парсинг XLSX файлов с сохранением структуры листов и ячеек.

        Ячейки читаются как есть (data_only=False): формулы остаются
        формулами — при обратной сборке неизменённые ячейки (формулы,
        числа, даты) не перезаписываются. Координаты непустых ячеек
        сохраняются в structure["segments"].
        """
        wb = load_workbook(io.BytesIO(content))

        segments = []
        structure = {"sheets": [], "segments": []}

        for sheet_name in wb.sheetnames:
            ws = wb[sheet_name]
            sheet_data = {"name": sheet_name, "rows": [], "comments": []}

            for row in ws.iter_rows():
                row_values = []
                for cell in row:
                    cell_str = _xlsx_cell_text(cell)
                    if cell_str:
                        row_values.append(cell_str)
                        segments.append(cell_str)
                        structure["segments"].append({
                            "kind": "cell",
                            "sheet": sheet_name,
                            "row": cell.row,
                            "col": cell.column
                        })
                    else:
                        row_values.append("")

                    # Комментарий ячейки (примечание Excel): текст и автор
                    # не видны в значениях ячеек — раньше не анонимизировались
                    # (примечания поддерживаются openpyxl; тредовые комментарии
                    # нового Excel openpyxl не читает — ограничение)
                    comment = cell.comment
                    if comment is not None:
                        c_text = _normalize_line(comment.text or "")
                        if c_text:
                            segments.append(c_text)
                            structure["segments"].append({
                                "kind": "xlsx_comment",
                                "sheet": sheet_name,
                                "row": cell.row,
                                "col": cell.column,
                            })
                            sheet_data["comments"].append({
                                "ref": cell.coordinate,
                                "author": (comment.author or "").strip(),
                                "text": c_text,
                            })
                        author = (comment.author or "").strip()
                        if author:
                            segments.append(author)
                            structure["segments"].append({
                                "kind": "xlsx_comment_author",
                                "sheet": sheet_name,
                                "row": cell.row,
                                "col": cell.column,
                            })
                sheet_data["rows"].append(row_values)

            structure["sheets"].append(sheet_data)

        # Markdown-представление: каждый лист -> markdown-таблица
        # (дисплейное представление через _fmt_cell_value: даты ISO,
        # без _x000D_ — сегменты text остаются через _cell_to_line);
        # комментарии ячеек — отдельными блоками после таблицы листа
        markdown_parts = []
        for sheet_name in wb.sheetnames:
            ws = wb[sheet_name]
            rows = []
            for row in ws.iter_rows():
                cells = [_fmt_cell_value(cell.value) for cell in row]
                if not any(cells):
                    continue
                rows.append(cells)
            markdown_parts.append(f"## {sheet_name}\n\n{_rows_to_markdown(rows)}")
            sheet_entry = next(
                (s for s in structure["sheets"] if s["name"] == sheet_name),
                None)
            for c in (sheet_entry or {}).get("comments", []):
                lines = [f"**[Комментарий {sheet_name}!{c['ref']}]**"]
                if c.get("author"):
                    lines.append(f"Автор: {c['author']}")
                lines.append(c["text"])
                markdown_parts.append("\n".join(lines))
        markdown = "\n\n".join(markdown_parts)

        return ParsedContent(
            text="\n".join(segments),
            structure=structure,
            metadata={"format": "xlsx", "sheets_count": len(wb.sheetnames)},
            markdown=markdown,
        )

    def _parse_xml(self, content: bytes) -> ParsedContent:
        """
        Парсинг XML файлов (включая MS Project XML)
        Извлекает текстовое содержимое, сохраняя структуру тегов
        """
        try:
            root = ET.fromstring(content)
        except ET.ParseError as e:
            raise ValueError(f"Ошибка парсинга XML: {e}")
        
        text_parts = []
        structure = {"elements": []}
        
        # Рекурсивно извлекаем текст из всех элементов
        def extract_text(element, path=""):
            current_path = f"{path}/{element.tag}" if path else element.tag
            
            # Текст элемента
            if element.text and element.text.strip():
                text = element.text.strip()
                text_parts.append(text)
                structure["elements"].append({
                    "path": current_path,
                    "text": text,
                    "type": "text"
                })
            
            # Атрибуты (могут содержать имена, названия)
            for attr_name, attr_value in element.attrib.items():
                if attr_value and len(attr_value) > 2:  # Игнорируем короткие значения
                    # Проверяем, может ли атрибут содержать PII
                    pii_attrs = ["name", "Name", "ResourceName", "Author", "Manager"]
                    if any(pii in attr_name for pii in pii_attrs):
                        text_parts.append(attr_value)
                        structure["elements"].append({
                            "path": f"{current_path}@{attr_name}",
                            "text": attr_value,
                            "type": "attribute"
                        })
            
            # Рекурсия для дочерних элементов
            for child in element:
                extract_text(child, current_path)
            
            # Tail текст (текст после закрывающего тега)
            if element.tail and element.tail.strip():
                tail_text = element.tail.strip()
                text_parts.append(tail_text)
                structure["elements"].append({
                    "path": f"{current_path}/tail",
                    "text": tail_text,
                    "type": "tail"
                })
        
        extract_text(root)
        
        full_text = "\n".join(text_parts)
        
        # Определяем тип XML (MS Project или другой)
        xml_type = "generic"
        if root.tag.endswith("Project") or "Project" in root.tag:
            xml_type = "msproject"
        
        return ParsedContent(
            text=full_text,
            structure=structure,
            metadata={
                "format": "xml",
                "xml_type": xml_type,
                "root_tag": root.tag,
                "elements_count": len(structure["elements"])
            },
            markdown=full_text,
        )
    
    def _parse_text(self, content: bytes) -> ParsedContent:
        """Парсинг текстовых файлов"""
        # Пытаемся определить кодировку
        try:
            text = content.decode("utf-8")
        except UnicodeDecodeError:
            try:
                text = content.decode("cp1251")  # Windows-1251 для русского
            except UnicodeDecodeError:
                text = content.decode("utf-8", errors="replace")
        
        return ParsedContent(
            text=text,
            structure={"type": "plain_text"},
            metadata={"format": "text", "encoding": "auto-detected"},
            markdown=text,
        )

class FileAssembler:
    """Сборщик файлов обратно из анонимизированного текста"""
    
    async def assemble(
        self,
        original_content: bytes,
        original_filename: str,
        anonymized_text: str,
        structure: dict,
        strip_hf_images: bool = True,
        scrub_metadata: bool = True,
        marker: Optional[str] = None,
    ) -> bytes:
        """
        Собрать файл обратно с анонимизированным содержимым

        Args:
            original_content: Оригинальное содержимое файла
            original_filename: Имя файла
            anonymized_text: Анонимизированный текст
            structure: Структура из ParsedContent
            strip_hf_images: Удалять картинки колонтитулов DOCX (логотипы);
                при де-анонимизации передавайте False — восстановленный
                файл должен остаться с оригинальным оформлением
            scrub_metadata: Обезличивать метаданные пакета DOCX
                (автор, компания, HLinks); False — для де-анонимизации
            marker: маркер копии в свойствах файла; None — прежний
                `ANON_MARKER` (режим `agent` пишет `hds-agent/<P>/<id>`)

        Returns:
            Бинарное содержимое файла с заменённым текстом
        """
        ext = Path(original_filename).suffix.lower()

        if ext == ".docx":
            return self._assemble_docx(
                original_content, anonymized_text, structure,
                strip_hf_images=strip_hf_images,
                scrub_metadata=scrub_metadata,
                marker=marker,
            )
        elif ext == ".xlsx":
            return self._assemble_xlsx(
                original_content, anonymized_text, structure,
                scrub_metadata=scrub_metadata,
                marker=marker,
            )
        elif ext == ".xml":
            return self._assemble_xml(original_content, anonymized_text, structure)
        elif ext in (".txt", ".md"):
            return anonymized_text.encode("utf-8")
        else:
            raise ValueError(f"Неподдерживаемый формат файла: {ext}")
    
    def _assemble_docx(
        self,
        original_content: bytes,
        anonymized_text: str,
        structure: dict,
        strip_hf_images: bool = True,
        scrub_metadata: bool = True,
        marker: Optional[str] = None,
    ) -> bytes:
        """Сборка DOCX файла: текст записывается обратно по координатам,
        сохранённым при парсинге (абзацы тела, ячейки таблиц, колонтитулы,
        текстовые фигуры). Сетка таблиц и стили абзацев сохраняются;
        неизменённые абзацы не затрагиваются.
        Из колонтитулов удаляются картинки (логотипы), а их media-файлы
        вымываются из пакета (см. REMOVE_HEADER_IMAGES)."""
        doc = Document(io.BytesIO(original_content))
        parts = anonymized_text.split("\n")
        segments = structure.get("segments", [])

        # Быстрый доступ к частям колонтитулов по имени части
        hf_by_part = {}
        hosts = {"document": doc.element}
        for hf in _docx_hf_objects(doc):
            pn = str(hf.part.partname)
            hf_by_part[pn] = hf
            hosts[pn] = hf.part.element

        # Часть комментариев (python-docx её сериализует при doc.save)
        comments_root = _comments_element(doc)
        comment_elems = (
            comments_root.findall(qn("w:comment"))
            if comments_root is not None else []
        )
        author_tokens: dict = {}  # исходный автор -> токен (для people.xml)

        for seg, part in zip(segments, parts):
            kind = seg["kind"]
            if kind == "para":
                para = doc.paragraphs[seg["para"]]
            elif kind == "cell_para":
                cell = doc.tables[seg["table"]].rows[seg["row"]].cells[seg["cell"]]
                para = cell.paragraphs[seg["para"]]
            elif kind == "nested_cell_para":
                try:
                    cell = _resolve_nested_cell(doc.tables, seg["path"])
                    para = cell.paragraphs[seg["para"]]
                except IndexError:
                    logger.warning(
                        "Пропущен сегмент вложенной таблицы: путь %s вне "
                        "диапазона", seg.get("path"))
                    continue
            elif kind == "hf_para":
                hf = hf_by_part.get(seg["part"])
                if hf is None:
                    logger.warning(
                        "Пропущен сегмент колонтитула %s: часть недоступна",
                        seg["part"])
                    continue
                para = hf.paragraphs[seg["para"]]
            elif kind == "hf_cell_para":
                hf = hf_by_part.get(seg["part"])
                if hf is None:
                    logger.warning(
                        "Пропущен сегмент колонтитула %s: часть недоступна",
                        seg["part"])
                    continue
                cell = hf.tables[seg["table"]].rows[seg["row"]].cells[seg["cell"]]
                para = cell.paragraphs[seg["para"]]
            elif kind == "nested_hf_cell_para":
                hf = hf_by_part.get(seg.get("part"))
                if hf is None:
                    logger.warning(
                        "Пропущен сегмент вложенной таблицы колонтитула %s: "
                        "часть недоступна", seg.get("part"))
                    continue
                try:
                    cell = _resolve_nested_cell(hf.tables, seg["path"])
                    para = cell.paragraphs[seg["para"]]
                except IndexError:
                    logger.warning(
                        "Пропущен сегмент вложенной таблицы колонтитула: "
                        "путь %s вне диапазона", seg.get("path"))
                    continue
            elif kind == "txbx_para":
                boxes = _txbx_para_elements(hosts.get(seg["host"], doc.element))
                try:
                    p_el = boxes[seg["txbx"]][seg["para"]]
                except IndexError:
                    logger.warning(
                        "Пропущен сегмент фигуры (%s/%s): индекс вне диапазона",
                        seg["host"], seg["txbx"])
                    continue
                para = Paragraph(p_el, None)
            elif kind == "comment_author":
                try:
                    comment_elems[seg["comment"]].set(qn("w:author"), part)
                except IndexError:
                    logger.warning(
                        "Пропущен автор комментария %s: индекс вне диапазона",
                        seg["comment"])
                    continue
                continue  # атрибут, не абзац — _set_paragraph_text не нужен
            elif kind == "comment_para":
                try:
                    p_el = (comment_elems[seg["comment"]]
                            .findall(qn("w:p"))[seg["para"]])
                except IndexError:
                    logger.warning(
                        "Пропущен текст комментария %s/%s: индекс вне "
                        "диапазона", seg["comment"], seg["para"])
                    continue
                para = Paragraph(p_el, None)
            else:
                logger.warning("Неизвестный тип сегмента: %s", kind)
                continue
            _set_paragraph_text(para, part)

        # Запоминаем соответствие «исходный автор комментария -> токен»
        # для чистки word/people.xml (имена авторов дублируются там)
        for seg, part in zip(segments, parts):
            if seg.get("kind") == "comment_author":
                for entry in structure.get("comments", []):
                    if (entry.get("index") == seg.get("comment")
                            and entry.get("author")):
                        author_tokens[entry["author"]] = part

        if scrub_metadata:
            _scrub_docx_metadata(doc)
            # Маркер версии парсера: повторная анонимизация по неизменённому
            # исходнику переиспользует копию только при совпадении версии
            doc.core_properties.comments = marker or ANON_MARKER
        else:
            # финальный (де-анонимизированный) файл не несёт служебный маркер
            doc.core_properties.comments = ""

        # Удаляем картинки (логотипы) из колонтитулов и вымываем их
        # байты из пакета — иначе логотипы остаются в word/media/
        do_strip = strip_hf_images and REMOVE_HF_IMAGES
        removed_images = 0
        if do_strip:
            removed_images = _strip_hf_images(doc)

        # Сохраняем в bytes
        output = io.BytesIO()
        doc.save(output)
        result = output.getvalue()

        if scrub_metadata and author_tokens:
            # Имена авторов комментариев дублируются в word/people.xml —
            # без чистки они утечут из анонимизированной копии
            result, scrubbed_people = _scrub_people_xml(result, author_tokens)
            if scrubbed_people:
                logger.info(
                    "Обезличено авторов комментариев в people.xml: %d",
                    scrubbed_people)

        if scrub_metadata:
            # Внешние цели гиперссылок (адреса сайтов, mailto:) не должны
            # оставаться в анонимизированной копии даже при замаскированном
            # тексте ссылки
            result, scrubbed_links = _scrub_hyperlink_targets(result)
            if scrubbed_links:
                logger.info(
                    "Обезличено внешних гиперссылок в пакете: %d",
                    scrubbed_links)

        if do_strip and removed_images:
            result, dropped = _drop_orphan_media(result)
            logger.info(
                "Удалено картинок из колонтитулов: %s (media-файлов из "
                "пакета: %s)", removed_images, dropped)
        return result

    def _assemble_xlsx(self, original_content: bytes, anonymized_text: str, structure: dict, scrub_metadata: bool = True, marker: Optional[str] = None) -> bytes:
        """Сборка XLSX файла: значения записываются обратно по координатам,
        сохранённым при парсинге. Ячейки, чей текст не изменился, не
        затрагиваются — это сохраняет формулы, числа и даты. Комментарии
        ячеек (текст и автор) восстанавливаются по своим координатам."""
        wb = load_workbook(io.BytesIO(original_content))
        parts = anonymized_text.split("\n")
        segments = structure.get("segments", [])

        for seg, part in zip(segments, parts):
            if seg["kind"] in ("xlsx_comment", "xlsx_comment_author"):
                ws = wb[seg["sheet"]]
                cell = ws.cell(row=seg["row"], column=seg["col"])
                comment = cell.comment
                if comment is None:
                    logger.warning(
                        "Пропущен комментарий %s!%s: ячейка без комментария",
                        seg["sheet"], cell.coordinate)
                    continue
                if seg["kind"] == "xlsx_comment_author":
                    if (comment.author or "") != part:
                        comment.author = part
                elif _normalize_line(comment.text or "") != part:
                    comment.text = part
                continue
            ws = wb[seg["sheet"]]
            cell = ws.cell(row=seg["row"], column=seg["col"])
            if _xlsx_cell_text(cell) != part:
                cell.value = _restore_cell_value(cell.value, part)

        output = io.BytesIO()
        wb.save(output)
        result = output.getvalue()

        if scrub_metadata:
            # Маркер версии парсера в свойствах копии (см. PARSER_VERSION)
            try:
                props = wb.properties
                # Метаданные пакета — такая же утечка, как текст (TR-7.4):
                # автор, последний редактор, заголовок, организация в описании
                props.creator = ""
                props.lastModifiedBy = ""
                props.title = ""
                props.subject = ""
                props.description = ""
                props.category = ""
                props.contentStatus = ""
                props.identifier = ""
                props.language = ""
                props.version = ""
                props.keywords = marker or ANON_MARKER
                buf = io.BytesIO()
                wb.save(buf)
                result = buf.getvalue()
            except Exception as exc:  # noqa: BLE001
                logger.warning("Не удалось записать маркер версии: %s", exc)
        return result

    def _assemble_xml(self, original_content: bytes, anonymized_text: str, structure: dict) -> bytes:
        """Сборка XML файла.

        Правка относительно anonymizer_proxy (P1b-приёмка §5): замена
        ПОЗИЦИОННАЯ, а не по `path`. Пути в structure НЕуникальны
        (два `Task/Name` дают одинаковый путь), и словарь path→текст
        перезатирал первые вхождения — текст после «анон → деан» не
        совпадал с исходным. Порядок обхода в parse и сборке совпадает
        (один и тот же DFS: text → PII-атрибуты → дети → tail), поэтому
        позиционное соответствие «entry_i ↔ строка i» точное.
        """
        root = ET.fromstring(original_content)

        anon_parts = anonymized_text.split("\n")
        entries = structure.get("elements", [])
        idx = 0

        pii_attrs = ["name", "Name", "ResourceName", "Author", "Manager"]

        def replace_text(element, path=""):
            nonlocal idx
            current_path = f"{path}/{element.tag}" if path else element.tag

            # Текст элемента
            if element.text and element.text.strip():
                if idx < len(entries) and idx < len(anon_parts):
                    element.text = anon_parts[idx]
                idx += 1

            # Атрибуты — только те, что parse внёс в text_parts
            for attr_name, attr_value in element.attrib.items():
                if attr_value and len(attr_value) > 2 and any(
                    pii in attr_name for pii in pii_attrs
                ):
                    if idx < len(anon_parts):
                        element.set(attr_name, anon_parts[idx])
                    idx += 1

            for child in element:
                replace_text(child, current_path)

            if element.tail and element.tail.strip():
                if idx < len(anon_parts):
                    element.tail = anon_parts[idx]
                idx += 1

        replace_text(root)

        # ET не поддерживает pretty_print, используем indent для форматирования
        ET.indent(root, space="  ")
        return ET.tostring(root, encoding="unicode").encode("utf-8")
