"""DOCX/XML: метаданные, комментарии, таблицы, колонтитулы (V2-36).

Выделено из `file_parser.py` без изменения тел; `cells` — единственная
внутренняя зависимость (`_normalize_line`, `_rows_to_markdown`).
`ANON_MARKER`/`PARSER_VERSION` живут в `models.py` и здесь не нужны.
"""
import io
import os
import posixpath
import re
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path
from typing import Optional

from docx import Document
from docx.oxml.ns import qn
from lxml import etree as _lxml
from openpyxl import load_workbook

from ..settings import logger
from .cells import _normalize_line, _rows_to_markdown
def _nearest_txbx(node):
    """Ближайший контейнер w:txbxContent для узла (или None)."""
    for anc in node.iterancestors(qn("w:txbxContent")):
        return anc
    return None


def _scrub_docx_metadata(doc) -> None:
    """Обезличить метаданные пакета DOCX.

    docProps/core.xml хранит автора и даты правок, docProps/app.xml —
    компанию, менеджера и гиперссылки заголовков (HLinks): в
    анонимизированной копии это такая же утечка PII, как текст документа.
    Вызывается только при АНОНИМИЗИРУЮЩЕЙ сборке (не при де-анонимизации).
    """
    try:
        cp = doc.core_properties
        cp.author = ""
        cp.last_modified_by = ""
        cp.comments = ""
        cp.subject = ""
        cp.keywords = ""
        cp.category = ""
    except Exception as exc:  # noqa: BLE001 - метаданные не должны ронять сборку
        logger.warning("Не удалось очистить core-properties: %s", exc)

    try:
        for part in doc.part.package.iter_parts():
            if str(part.partname) != "/docProps/app.xml":
                continue
            xml = part.blob.decode("utf-8", errors="ignore")
            cleaned = re.sub(r"<HLinks>.*?</HLinks>", "", xml, flags=re.S)
            cleaned = re.sub(r"<Company>.*?</Company>", "", cleaned, flags=re.S)
            cleaned = re.sub(r"<Manager>.*?</Manager>", "", cleaned, flags=re.S)
            if cleaned != xml:
                part._blob = cleaned.encode("utf-8")
    except Exception as exc:  # noqa: BLE001
        logger.warning("Не удалось очистить docProps/app.xml: %s", exc)


def _p_element_text(p_el) -> str:
    """Полный текст абзаца по его XML-элементу: включает содержимое
    гиперссылок (w:hyperlink), которое теряет python-docx .text, и
    исключает текст чужих/вложенных фигур — у абзаца внутри фигуры
    учитывается только её собственный w:txbxContent."""
    own_box = _nearest_txbx(p_el)
    parts = []
    for node in p_el.iter(qn("w:t")):
        if _nearest_txbx(node) is not own_box:
            continue
        parts.append(node.text or "")
    return "".join(parts)


def _table_to_markdown(table) -> str:
    """docx Table -> markdown-таблица (сохраняет сетку ячеек)."""
    rows = []
    for row in table.rows:
        cells = []
        for cell in row.cells:
            cell_text = "\n".join(
                _p_element_text(p._p) for p in cell.paragraphs)
            cells.append(_normalize_line(cell_text))
        rows.append(cells)
    return _rows_to_markdown(rows)


def _table_to_markdown_deep(table) -> str:
    """Markdown таблицы вместе с вложенными в её ячейки таблицами."""
    parts = [_table_to_markdown(table)]
    for row in table.rows:
        for cell in row.cells:
            for ntab in _cell_tables(cell):
                parts.append(_table_to_markdown_deep(ntab))
    return "\n\n".join(parts)


def _cell_tables(cell) -> list:
    """Вложенные таблицы ячейки (python-docx 1.2+: _Cell.tables).

    Вложенные таблицы не видны ни doc.tables (только верхний уровень), ни
    cell.paragraphs — титульные листы («УТВЕРЖДАЮ», шапки) оставались
    неанонимизированными (багрепорт 2026-09-08).
    """
    try:
        return list(cell.tables)
    except Exception:  # noqa: BLE001 - битая вложенная таблица не роняет парсинг
        return []


def _emit_nested_cell_paras(cell, path, kind, part,
                            segments, structure, paras_out=None) -> None:
    """Рекурсивно добавить сегменты абзацев вложенных таблиц ячейки.

    path — цепочка координат [[t, r, c], ...]: первый триплет — таблица
    верхнего уровня (doc.tables / hf.tables) + строка + ячейка, каждый
    следующий — вложенная таблица внутри текущей ячейки + строка + ячейка.
    paras_out — куда дополнительно сложить тексты (entry["paras"] блока
    markdown).
    """
    for nt_idx, ntab in enumerate(_cell_tables(cell)):
        for r_idx, row in enumerate(ntab.rows):
            for c_idx, ncell in enumerate(row.cells):
                for p_idx, para in enumerate(ncell.paragraphs):
                    text = _normalize_line(_p_element_text(para._p))
                    if text:
                        segments.append(text)
                        seg = {
                            "kind": kind,
                            "path": path + [[nt_idx, r_idx, c_idx]],
                            "para": p_idx,
                        }
                        if part is not None:
                            seg["part"] = part
                        structure["segments"].append(seg)
                        if paras_out is not None:
                            paras_out.append(text)
                _emit_nested_cell_paras(
                    ncell, path + [[nt_idx, r_idx, c_idx]],
                    kind, part, segments, structure, paras_out)


def _resolve_nested_cell(tables, path):
    """Ячейка по цепочке координат вложенности (см. _emit_nested_cell_paras)."""
    t, r, c = path[0]
    cell = tables[t].rows[r].cells[c]
    for t2, r2, c2 in path[1:]:
        cell = _cell_tables(cell)[t2].rows[r2].cells[c2]
    return cell


# Namespace расширенных свойств комментариев Word (people.xml и пр.)
_W15_NS = "http://schemas.microsoft.com/office/word/2012/wordml"


def _comments_element(doc):
    """Корень word/comments.xml или None, если части комментариев нет."""
    for part in doc.part.package.iter_parts():
        if str(part.partname) == "/word/comments.xml":
            try:
                return part.element
            except AttributeError:
                return None
    return None


def read_anon_marker(path) -> Optional[str]:
    """Маркер версии анонимизатора из свойств копии (DOCX/XLSX).

    None — маркера нет (копия создана старой версией или файл другого
    формата): такую копию переиспользовать нельзя.
    """
    ext = Path(path).suffix.lower()
    try:
        if ext == ".docx":
            props = Document(str(path)).core_properties
            return props.comments
        if ext == ".xlsx":
            wb = load_workbook(str(path), read_only=True)
            try:
                return wb.properties.keywords
            finally:
                wb.close()
    except Exception:  # noqa: BLE001 - нечитаемая копия = переиспользовать нельзя
        return None
    return None


def _scrub_people_xml(docx_bytes: bytes, author_tokens: dict) -> tuple[bytes, int]:
    """Заменить имена авторов комментариев в word/people.xml их токенами.

    Имена авторов живут не только в w:author/comments.xml, но и в
    word/people.xml (w15:person) — без этого авторы утечут из
    анонимизированной копии. Возвращает (новые байты пакета, число замен).
    """
    if not author_tokens:
        return docx_bytes, 0
    with zipfile.ZipFile(io.BytesIO(docx_bytes)) as zin:
        infos = zin.infolist()
        data = {i.filename: zin.read(i.filename) for i in infos}
    name = "word/people.xml"
    if name not in data:
        return docx_bytes, 0
    try:
        root = _lxml.fromstring(data[name])
    except Exception:  # noqa: BLE001 - битый people.xml не роняет сборку
        return docx_bytes, 0
    changed = 0
    for person in root.iter(f"{{{_W15_NS}}}person"):
        val = person.get(f"{{{_W15_NS}}}author")
        if val in author_tokens:
            person.set(f"{{{_W15_NS}}}author", author_tokens[val])
            changed += 1
        # userId в presenceInfo часто равен имени автора (логину) — тоже PII
        for presence in person.iter(f"{{{_W15_NS}}}presenceInfo"):
            uid = presence.get(f"{{{_W15_NS}}}userId")
            if uid in author_tokens:
                presence.set(f"{{{_W15_NS}}}userId", author_tokens[uid])
                changed += 1
    if not changed:
        return docx_bytes, 0
    data[name] = _lxml.tostring(
        root, xml_declaration=True, encoding="UTF-8", standalone=True)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zout:
        for i in infos:
            zout.writestr(i, data[i.filename])
    return buf.getvalue(), changed


def _set_paragraph_text(para, text: str) -> None:
    """Заменить текст абзаца (включая текст гиперссылок), сохранив сам
    абзац и его стиль. Неизменённые абзацы не затрагиваются. Текст внутри
    вложенных фигур не трогается — у него свои сегменты."""
    p_el = para._p
    if _normalize_line(_p_element_text(p_el)) == text:
        return
    own_box = _nearest_txbx(p_el)

    # Поля Word (PAGE, NUMPAGES, перекрёстные ссылки...): в изменённом
    # абзаце структура полей удаляется. Word вычисляет значения полей при
    # рендере и дорисовывает их поверх анонимизированного текста — футер
    # «Страница 2 из 27» после маскировки превращается в «[LOC_11]227»
    # (токен + «живые» номера страницы). Неизменённые абзацы не затрагиваются
    # (ранний выход выше) — поля там работают как раньше, а де-анонимизация
    # возвращает исходный текст, и поля оживают снова.
    for r in list(p_el.iter(qn("w:r"))):
        if _nearest_txbx(r) is not own_box:
            continue
        if (r.find(qn("w:fldChar")) is not None
                or r.find(qn("w:instrText")) is not None):
            parent = r.getparent()
            if parent is not None:
                parent.remove(r)
    for fs in list(p_el.iter(qn("w:fldSimple"))):
        if _nearest_txbx(fs) is own_box:
            parent = fs.getparent()
            if parent is not None:
                parent.remove(fs)

    targets = [
        t for t in p_el.iter(qn("w:t"))
        if _nearest_txbx(t) is own_box
    ]
    if targets:
        for t in targets:
            t.text = ""
        first = targets[0]
        first.text = text
        first.set("{http://www.w3.org/XML/1998/namespace}space", "preserve")
    else:
        para.add_run(text)


# ==================== DOCX: колонтитулы, фигуры, картинки ====================

# Теги с изображениями (Clark-нотация; префиксы nsmap python-docx не
# гарантирует для pic/a/v, поэтому используем явные URI)
_PIC_TAG = "{http://schemas.openxmlformats.org/drawingml/2006/picture}pic"
_BLIP_TAG = "{http://schemas.openxmlformats.org/drawingml/2006/main}blip"
_IMAGEDATA_TAG = "{urn:schemas-microsoft-com:vml}imagedata"

# Удалять картинки (логотипы) из колонтитулов анонимизированных DOCX.
# Отключается REMOVE_HEADER_IMAGES=0
REMOVE_HF_IMAGES = os.getenv(
    "REMOVE_HEADER_IMAGES", "1"
).strip().lower() in ("1", "true", "yes", "on")


def _docx_hf_objects(doc):
    """Уникальные части колонтитулов DOCX в детерминированном порядке.

    Пропускаются колонтитулы «как в предыдущем разделе» (нет собственной
    части) и повторные ссылки разных секций на одну и ту же часть — иначе
    сегменты задвоятся и нарушится соответствие «строка текста <-> сегмент»,
    на котором строится обратная сборка.
    """
    seen = set()
    result = []
    for section in doc.sections:
        for hf in (
            section.header,
            section.footer,
            section.first_page_header,
            section.first_page_footer,
            section.even_page_header,
            section.even_page_footer,
        ):
            try:
                if hf.is_linked_to_previous:
                    continue
            except Exception:  # noqa: BLE001 - битая ссылка не должна ронять парсинг
                continue
            partname = str(hf.part.partname)
            if partname in seen:
                continue
            seen.add(partname)
            result.append(hf)
    return result


def _top_txbx_contents(root):
    """Корневые w:txbxContent (без вложенных) в порядке следования.

    Вложенные фигуры обрабатываются вместе с внешним контейнером, чтобы
    каждый абзац попал в сегменты ровно один раз.
    """
    result = []
    for el in root.iter(qn("w:txbxContent")):
        if any(True for _ in el.iterancestors(qn("w:txbxContent"))):
            continue
        result.append(el)
    return result


def _txbx_para_elements(root):
    """Для каждого корневого w:txbxContent — список его элементов w:p.

    Используется и при парсинге, и при сборке — порядок индексов обязан
    совпадать (детерминированный обход lxml).
    """
    return [list(content.iter(qn("w:p"))) for content in _top_txbx_contents(root)]


def _strip_hf_images(doc) -> int:
    """Удалить картинки из всех частей колонтитулов.

    Затрагиваются только узлы с изображениями: w:drawing, содержащие
    pic:pic или a:blip, и w:pict с v:imagedata. Фигуры-надписи без
    картинок не удаляются — их текст уже анонимизирован.
    Попутно удаляются Relationship-записи удалённых картинок, иначе
    media-файлы остаются в пакете (связь делает их «используемыми»).
    """
    removed = 0
    for hf in _docx_hf_objects(doc):
        root = hf.part.element
        targets = []  # собираем заранее: удаление во время iter небезопасно
        rids = set()  # rId картинок для последующей чистки .rels части
        for el in root.iter():
            if el.tag == qn("w:drawing"):
                if (el.find(f".//{_PIC_TAG}") is not None
                        or el.find(f".//{_BLIP_TAG}") is not None):
                    targets.append(el)
            elif el.tag == qn("w:pict"):
                if el.find(f".//{_IMAGEDATA_TAG}") is not None:
                    targets.append(el)
        for el in targets:
            for node in el.iter():
                for attr in (qn("r:embed"), qn("r:id"), qn("r:link")):
                    rid = node.get(attr)
                    if rid:
                        rids.add(rid)
            parent = el.getparent()
            if parent is not None:
                parent.remove(el)
                removed += 1
        for rid in rids:
            try:
                hf.part.drop_rel(rid)
            except (KeyError, AttributeError):
                # Связи может не быть (external) либо старая версия python-docx
                logger.debug("Не удалось удалить связь %s части %s",
                             rid, hf.part.partname)
    return removed


def _drop_orphan_media(docx_bytes: bytes) -> tuple[bytes, int]:
    """Вымыть из DOCX-пакета media-файлы без ссылок в .rels.

    После удаления картинок из колонтитулов их байты остаются лежать в
    word/media/ — это утечка (логотипы читаются из ZIP напрямую).
    Попутно чистятся осиротевшие Relationship-записи, чтобы пакет
    оставался валидным. Возвращает (новые байты, число удалённых файлов).
    """
    with zipfile.ZipFile(io.BytesIO(docx_bytes)) as zin:
        infos = zin.infolist()
        data = {i.filename: zin.read(i.filename) for i in infos}

    def resolve(base_dir: str, target: str) -> str:
        return posixpath.normpath(posixpath.join(base_dir, target)).lstrip("/")

    # 1) Какие части реально используются (все .rels, только Internal)
    used = set()
    for name, blob in data.items():
        if not name.endswith(".rels"):
            continue
        base_dir = posixpath.dirname(posixpath.dirname(name))
        root = ET.fromstring(blob)
        for rel in root:
            if (rel.get("TargetMode") or "Internal").lower() == "external":
                continue
            used.add(resolve(base_dir, rel.get("Target", "")))

    dropped = {
        n for n in data
        if n.startswith("word/media/") and n not in used
    }
    if not dropped:
        return docx_bytes, 0

    # 2) Чистим .rels от связей с удалёнными частями
    for name in list(data):
        if not name.endswith(".rels"):
            continue
        base_dir = posixpath.dirname(posixpath.dirname(name))
        root = ET.fromstring(data[name])
        changed = False
        for rel in list(root):
            tmode = (rel.get("TargetMode") or "Internal").lower()
            resolved = (rel.get("Target", "") if tmode == "external"
                        else resolve(base_dir, rel.get("Target", "")))
            if resolved in dropped:
                root.remove(rel)
                changed = True
        if changed:
            data[name] = ET.tostring(
                root, xml_declaration=True, encoding="UTF-8")

    # 3) Перезаписываем пакет без удалённых media
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zout:
        for i in infos:
            if i.filename in dropped:
                continue
            zout.writestr(i, data[i.filename])
    return buf.getvalue(), len(dropped)


def _scrub_hyperlink_targets(docx_bytes: bytes) -> tuple[bytes, int]:
    """Заменить внешние цели гиперссылок в *.rels пакета на нейтральное «#».

    Адрес сайта/почты может храниться не только в тексте (его маскирует
    NER-слой), но и в Relationship-целях гиперссылок: тогда он утечёт из
    анонимизированной копии даже при замаскированном тексте ссылки.
    Возвращает (новые байты пакета, число обезличенных ссылок).
    Вызывается только при АНОНИМИЗИРУЮЩЕЙ сборке (не при де-анонимизации).
    """
    with zipfile.ZipFile(io.BytesIO(docx_bytes)) as zin:
        infos = zin.infolist()
        data = {i.filename: zin.read(i.filename) for i in infos}

    changed = 0
    for name, blob in data.items():
        if not name.endswith(".rels"):
            continue
        try:
            root = ET.fromstring(blob)
        except ET.ParseError:
            continue
        modified = False
        for rel in root:
            if (rel.get("TargetMode") or "Internal").lower() != "external":
                continue
            if "hyperlink" not in (rel.get("Type") or "").lower():
                continue
            target = rel.get("Target") or ""
            if re.match(r"(?i)^(https?://|ftp://|mailto:|www\.)", target):
                rel.set("Target", "#")
                modified = True
                changed += 1
        if modified:
            data[name] = ET.tostring(
                root, xml_declaration=True, encoding="UTF-8")

    if not changed:
        return docx_bytes, 0

    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zout:
        for i in infos:
            zout.writestr(i, data[i.filename])
    return buf.getvalue(), changed
