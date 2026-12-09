"""Модель результата парсинга и версия маркера (V2-35, PLAN_V2 фаза G).

Маркер пишется в свойства анонимизированной копии (DOCX: docProps/core.xml →
comments; XLSX: keywords). Повторная анонимизация неизменённого исходника
переиспользует копию ТОЛЬКО при совпадении версии.
"""
from dataclasses import dataclass, field
@dataclass
class ParsedContent:
    """Результат парсинга файла"""
    text: str = ""
    structure: dict = field(default_factory=dict)  # Сохранение структуры для обратной сборки
    metadata: dict = field(default_factory=dict)
    markdown: str = ""  # Форматированное markdown-представление (с таблицами)


# Версия экстрактора/сборщика. Записывается маркером в свойства
# анонимизированной копии (DOCX: docProps/core.xml → comments;
# XLSX: keywords). Повторная анонимизация по неизменённому исходнику
# переиспользует копию ТОЛЬКО при совпадении версии — копии, созданные
# другой версией парсера (например, до добавления поддержки вложенных
# таблиц/комментариев), автоматически пересоздаются.
PARSER_VERSION = "3"
ANON_MARKER_PREFIX = "anonymizer_proxy/parser:"
ANON_MARKER = ANON_MARKER_PREFIX + PARSER_VERSION
