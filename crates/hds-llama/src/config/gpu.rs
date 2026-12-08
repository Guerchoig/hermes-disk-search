//! `gpu.*`: бюджет VRAM, политика вытеснения и раскладка ролей по картам.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 14»: часть бывшего `config.rs` —
//! [`GpuPolicy`] (§8.6.2), [`GpuDeviceAssignment`]/[`GpuPreset`] (M6 §3.1/§3.4),
//! [`AccelFacts`] (факты об ускорителях для пресетов) и [`GpuConfig`] с
//! бюджетами VRAM (§A4), приоритетами вытеснения и разбором секции `gpu.*`
//! ([`parse_gpu`]). Логика, дефолты и тексты предупреждений не менялись.

use std::collections::BTreeMap;

use serde_yaml::Value;

use crate::cluster::Device;
use crate::device::{accelerators, vendor_of};
use crate::vram::VramSource;

use super::whisper::TRANSCRIBE_ROLE;
use super::{dig, dig_bool, dig_i64, dig_str, replica_index, role_base, ROLES};

/// `gpu.policy` — как диспетчер реагирует на конкуренцию запроса и индексации
/// (§8.6.2 основного плана). По умолчанию запрос важнее индексации.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuPolicy {
    /// Запрос важнее: пауза индексации + выгрузка индексных ролей по приоритетам.
    QueryPriority,
    /// Индексация важнее: индексные роли не трогаем, запрос получает отчёт о нехватке.
    IndexingPriority,
    /// Ничего не делаем автоматически — только отчёт (ручной режим).
    Manual,
}

impl GpuPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            GpuPolicy::QueryPriority => "query_priority",
            GpuPolicy::IndexingPriority => "indexing_priority",
            GpuPolicy::Manual => "manual",
        }
    }

    /// Разбор значения ключа (неизвестное ⇒ `QueryPriority`, как в §8.6.2).
    pub fn parse(s: &str) -> GpuPolicy {
        match s.trim().to_lowercase().as_str() {
            "indexing_priority" | "indexing-priority" | "index" => GpuPolicy::IndexingPriority,
            "manual" | "off" | "none" => GpuPolicy::Manual,
            _ => GpuPolicy::QueryPriority,
        }
    }
}

/// Раскладка одной карты (M6 §3.1): наш индекс + роли, которым она назначена.
///
/// Источник — `gpu.devices` в `config.yaml`:
///
/// ```yaml
/// gpu:
///   devices:
///     - { index: 1, roles: [chat] }
///     - { index: 2, roles: [embedding, rerank, whisper] }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDeviceAssignment {
    /// Наш индекс устройства: `0` — CPU, `1..N` — ускорители в порядке перечисления
    /// движка (то же семантика, что у `gpu.device_index`).
    pub index: i32,
    /// Роли, назначенные этой карте (имена из `ROLES`).
    pub roles: Vec<String>,
}

/// Пресет раскладки ролей по картам (M6 T4 §3.4) — вендор-гомогенные конфиги
/// из «коробки». Назначает **существующие** роли конфига на карты (реплики
/// `chat-N`/`whisper-N` по-прежнему объявляются явно, как в T2); явная
/// `gpu.devices` сильнее пресета, `llm_server.<role>.device` — сильнее всего.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuPreset {
    /// Пресет не задан (компат: все роли на `gpu.device_index`).
    None,
    /// `NVIDIA: одна карта` — все роли на первую карту; масштаб — `parallel`
    /// и/или явная реплика `chat-2` (делят ту же карту).
    NvidiaOne,
    /// `NVIDIA: N карт` — чат-реплики и `whisper` раскладываются по картам
    /// (round-robin), индексация (`embedding`/`rerank`) — на выделенной.
    NvidiaN,
    /// `AMD: N карт` (Vulkan) — раскладка как у `nvidia-n`.
    AmdN,
    /// `Apple Silicon` (Metal) — всё на первую карту.
    Apple,
}

impl GpuPreset {
    /// Разбор `gpu.preset`; `None` — неизвестное значение (в `build` → warning).
    pub fn parse(s: &str) -> Option<GpuPreset> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "off" => Some(GpuPreset::None),
            "nvidia-one" | "nvidia-1" | "nvidia-one-card" => Some(GpuPreset::NvidiaOne),
            "nvidia-n" | "nvidia" | "nvidia-multi" => Some(GpuPreset::NvidiaN),
            "amd-n" | "amd" | "amd-multi" => Some(GpuPreset::AmdN),
            "apple" | "apple-silicon" | "metal" | "apple-metal" => Some(GpuPreset::Apple),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            GpuPreset::None => "none",
            GpuPreset::NvidiaOne => "nvidia-one",
            GpuPreset::NvidiaN => "nvidia-n",
            GpuPreset::AmdN => "amd-n",
            GpuPreset::Apple => "apple",
        }
    }

    /// Вендор, которого требует пресет (`None` — не требует, `apple` — Metal).
    pub fn required_vendor(&self) -> Option<&'static str> {
        match self {
            GpuPreset::NvidiaOne | GpuPreset::NvidiaN => Some("nvidia"),
            GpuPreset::AmdN => Some("amd"),
            GpuPreset::Apple => Some("apple"),
            GpuPreset::None => None,
        }
    }

    /// Пресет по фактам об ускорителях (`gpu.autodetect: true`): только
    /// вендор-гомогенные наборы, иначе `None` (смешанные вендоры/UMA — §2).
    pub fn autodetect(facts: &AccelFacts) -> GpuPreset {
        let vendors = facts.unique_vendors();
        if facts.count == 0 || vendors.len() != 1 {
            return GpuPreset::None;
        }
        match vendors[0] {
            "nvidia" => {
                if facts.count >= 2 {
                    GpuPreset::NvidiaN
                } else {
                    GpuPreset::NvidiaOne
                }
            }
            "amd" => GpuPreset::AmdN,
            "apple" => GpuPreset::Apple,
            _ => GpuPreset::None,
        }
    }

    /// Раскладка пресета для **существующих** ролей конфига. Fail-fast с числами,
    /// если карт нет или вендор не совпал (§2/§3.5).
    pub fn layout(
        &self,
        facts: &AccelFacts,
        roles: &[String],
    ) -> std::result::Result<Vec<GpuDeviceAssignment>, String> {
        if *self == GpuPreset::None {
            return Ok(Vec::new());
        }
        if facts.count == 0 {
            return Err(format!(
                "пресет gpu.preset={}: ускорителей не найдено (только CPU) — раскладка \
                 невозможна; проверьте `llm-host devices`",
                self.as_str()
            ));
        }
        if let Some(want) = self.required_vendor() {
            let vendors = facts.unique_vendors();
            if !vendors.is_empty() && !vendors.contains(&want) {
                return Err(format!(
                    "пресет gpu.preset={} ожидает карты {want} — найдено: {}; смешанные \
                     вендоры/чужие карты не поддерживаются (§2)",
                    self.as_str(),
                    vendors.join(" + ")
                ));
            }
        }
        let n = facts.count as i32;
        let mut map: BTreeMap<i32, Vec<String>> = BTreeMap::new();
        if matches!(self, GpuPreset::NvidiaOne | GpuPreset::Apple) {
            // Одна карта: все роли на неё (масштаб — `parallel`/явная реплика).
            for r in roles {
                map.entry(1).or_default().push(r.clone());
            }
        } else {
            // N карт: chat-реплики и whisper — round-robin по картам; индексация
            // (embedding/rerank) — одним экземпляром на выделенной (последней)
            // карте («лёгкая добавка», §3.4); прочие — на первую.
            let mut chats: Vec<&String> = roles.iter().filter(|r| role_base(r) == "chat").collect();
            chats.sort_by_key(|r| replica_index(r).unwrap_or(0));
            for (i, r) in chats.iter().enumerate() {
                map.entry(1 + (i as i32 % n))
                    .or_default()
                    .push((*r).clone());
            }
            let mut whisps: Vec<&String> =
                roles.iter().filter(|r| role_base(r) == "whisper").collect();
            whisps.sort_by_key(|r| replica_index(r).unwrap_or(0));
            for (i, r) in whisps.iter().enumerate() {
                map.entry(1 + (i as i32 % n))
                    .or_default()
                    .push((*r).clone());
            }
            for r in roles {
                let base = role_base(r);
                if base == "chat" || base == "whisper" {
                    continue;
                }
                let card = if base == "embedding" || base == "rerank" {
                    n
                } else {
                    1
                };
                map.entry(card).or_default().push(r.clone());
            }
        }
        Ok(map
            .into_iter()
            .map(|(index, roles)| GpuDeviceAssignment { index, roles })
            .collect())
    }
}

/// Факты об ускорителях, нужные пресету/автодетекту (M6 T4 §3.4): число карт и
/// вендоры по ним. Собирается из устройств движка в реестре/хосте/`diag`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccelFacts {
    pub count: usize,
    /// Вендоры по картам (`nvidia`/`amd`/`intel`/`apple`/`unknown`).
    pub vendors: Vec<String>,
}

impl AccelFacts {
    /// Собрать факты из устройств движка (ускорители в порядке перечисления).
    pub fn from_devices(devices: &[Device]) -> AccelFacts {
        let acc = accelerators(devices);
        AccelFacts {
            count: acc.len(),
            vendors: acc
                .iter()
                .map(|d| vendor_of(&d.description_or_name()).to_string())
                .collect(),
        }
    }

    /// Уникальные вендоры (отсортированы) — для гомогенности (§2) и подсказок.
    pub fn unique_vendors(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.vendors.iter().map(|s| s.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

/// `gpu.*`: бюджет VRAM, устройство и приоритеты вытеснения (§A4).
#[derive(Debug, Clone)]
pub struct GpuConfig {
    /// Наш индекс устройства: `0` — CPU, `1` — первый GPU (§A2).
    pub device_index: i32,
    /// Раскладка ролей по картам (M6 §3.1, `gpu.devices`). Пустой список —
    /// раскладки нет, все роли идут на карту `device_index` (компат).
    pub devices: Vec<GpuDeviceAssignment>,
    /// Пресет раскладки (M6 T4 §3.4): `gpu.preset`. `None` — не задан. Пресет
    /// применяется, только если `devices` пуст (явная раскладка сильнее).
    pub preset: GpuPreset,
    /// Автодетект раскладки (M6 T4 §3.4): `gpu.autodetect`. По умолчанию выключен
    /// — раскладка только по явному ключу (`gpu.preset`/`gpu.devices`). При `true`
    /// и пустых `devices`/`preset` пресет подбирается по вендорам карт.
    pub autodetect: bool,
    /// Явно ли задан `gpu.n_gpu_layers` в конфиге (иначе уважаем legacy `-ngl`).
    pub n_gpu_layers_set: bool,
    pub n_gpu_layers: i32,
    pub reserve_mb: u64,
    pub vram_budget_mb: Option<u64>,
    pub evict_idle_sec: u64,
    /// Приоритеты вытеснения: chat 100, transcribe 60, embedding 40, rerank 30,
    /// whisper 20 (см. [`TRANSCRIBE_ROLE`]).
    pub priorities: BTreeMap<String, i32>,
    /// `gpu.policy` (A4 шаг 2): что делать при нехватке VRAM.
    pub policy: GpuPolicy,
    /// `gpu.pause_index_on_query` (A4 шаг 2): ставить `index.pause` на время запроса.
    pub pause_index_on_query: bool,
    /// `gpu.external_vram_mb`: вычет на чужих потребителей GPU (по умолчанию 0 —
    /// из бюджета не вычитаем; ключ-ручка для диагностики).
    pub external_vram_mb: u64,
    /// `gpu.vram_source`: источник истины по свободной VRAM (`nvml` по умолчанию).
    pub vram_source: VramSource,
    /// `gpu.abandoned_request_sec`: страж брошенных запросов. Если один вызов
    /// движка держится дольше порога (клиент оборвал запрос по своему таймауту,
    /// отмены в API движка нет), резидент завершается штатной уборкой — GPU
    /// освобождается. `0` — выключить; по умолчанию 900 с.
    pub abandoned_request_sec: u64,
}

impl Default for GpuConfig {
    fn default() -> Self {
        let mut priorities = BTreeMap::new();
        priorities.insert("chat".to_string(), 100);
        // P3 (§2.2 анонимизации): роль аренды GLiNER — приоритет chat;
        // инстанса в кластере нет, lease идёт через /internal/anon/enter|exit.
        priorities.insert(crate::dispatch::ANON_ROLE.to_string(), 100);
        priorities.insert(TRANSCRIBE_ROLE.to_string(), 60);
        priorities.insert("embedding".to_string(), 40);
        priorities.insert("rerank".to_string(), 30);
        priorities.insert("whisper".to_string(), 20);
        GpuConfig {
            device_index: 1, // первый GPU: без явного выбора движок может уйти на CPU (R32)
            devices: Vec::new(),
            preset: GpuPreset::None,
            autodetect: false,
            n_gpu_layers_set: false,
            n_gpu_layers: -1,
            reserve_mb: 1024,
            vram_budget_mb: None,
            evict_idle_sec: 600, // решение заказчика 29.09.2026
            priorities,
            policy: GpuPolicy::QueryPriority, // §8.6.2: запрос важнее индексации
            pause_index_on_query: true,
            external_vram_mb: 0,
            vram_source: VramSource::Nvml, // R29: только NVML — источник истины
            abandoned_request_sec: 900,    // страж брошенных запросов (15 мин)
        }
    }
}

impl GpuConfig {
    /// Свободная VRAM, которой реально можно распоряжаться (A4 шаг 2).
    ///
    /// * источник замера — NVML (или, при `gpu.vram_source: engine`, `list_devices` —
    ///   **недостоверно**, R29);
    /// * `gpu.vram_budget_mb`, если задан, **сужает** замер (ручка для проверки
    ///   критерия A-7: «искусственно сузили бюджет → появились точные цифры нехватки»);
    /// * `gpu.external_vram_mb` вычитается как чужая занятость GPU.
    ///
    /// `None` означает «замера нет» — диспетчер не гадает и сообщает об этом.
    pub fn effective_free_mib(&self, measured_free_mib: Option<u64>) -> Option<u64> {
        let free = measured_free_mib?;
        let free = match self.vram_budget_mb {
            Some(cap) => free.min(cap),
            None => free,
        };
        Some(free.saturating_sub(self.external_vram_mb))
    }

    /// Приоритет роли для вытеснения: чем меньше число, тем раньше она выгружается.
    /// Роль, которой нет в `gpu.priorities`, получает 0 (вытесняется первой) —
    /// так новая роль не сможет незаметно «выдавить» чат.
    pub fn priority_of(&self, role: &str) -> i32 {
        self.priorities.get(role).copied().unwrap_or(0)
    }

    /// Карта роли из раскладки `gpu.devices` (M6 §3.1).
    ///
    /// Возвращает индексы **всех** карт, на которых назначена роль (по порядку
    /// в конфиге); пусто — роль не назначена явно. Валидность («ровно одна
    /// карта на роль», §3.5) проверяет планировщик (`registry::plan_role`).
    pub fn role_assignments(&self, role: &str) -> Vec<i32> {
        self.devices
            .iter()
            .filter(|a| a.roles.iter().any(|r| r == role))
            .map(|a| a.index)
            .collect()
    }

    /// Эффективная раскладка ролей по картам (M6 T4 §3.4). Приоритет источников:
    /// явная `gpu.devices` → `gpu.preset` → автодетект (`gpu.autodetect: true`) →
    /// компат (пусто, все роли на `gpu.device_index`). `role_names` — роли,
    /// объявленные в конфиге (пресет раскладывает именно их). Ошибка — fail-fast
    /// с числами (нет карт / вендор пресета не найден).
    pub fn effective_layout(
        &self,
        facts: &AccelFacts,
        role_names: &[String],
    ) -> std::result::Result<Vec<GpuDeviceAssignment>, String> {
        // Явная раскладка сильнее пресета (§3.4).
        if !self.devices.is_empty() {
            return Ok(self.devices.clone());
        }
        let preset = if self.preset != GpuPreset::None {
            self.preset
        } else if self.autodetect {
            GpuPreset::autodetect(facts)
        } else {
            GpuPreset::None
        };
        if preset == GpuPreset::None {
            return Ok(Vec::new());
        }
        preset.layout(facts, role_names)
    }

    /// Строка о пресете/автодетекте для логов/`hds-llama-tools`: `llm_host_plan` (M6 T4 §3.4).
    /// `None` — раскладка не задана пресетом (компат или явная `gpu.devices`).
    pub fn preset_note(&self, facts: &AccelFacts) -> Option<String> {
        let vendors = facts.unique_vendors();
        let vendor_txt = if vendors.is_empty() {
            "неизвестно".to_string()
        } else {
            vendors.join(" + ")
        };
        if !self.devices.is_empty() {
            return Some(format!(
                "раскладка gpu.devices: {} записей (пресет не применяется — явная раскладка \
                 сильнее пресета)",
                self.devices.len()
            ));
        }
        if self.preset != GpuPreset::None {
            return Some(format!(
                "пресет раскладки gpu.preset={} (ускорителей: {}, вендоры: {})",
                self.preset.as_str(),
                facts.count,
                vendor_txt
            ));
        }
        if self.autodetect {
            return Some(match GpuPreset::autodetect(facts) {
                GpuPreset::None => format!(
                    "gpu.autodetect=true, но пресет не подобран (ускорителей: {}, вендоры: {}; \
                     смешанные вендоры/UMA не поддерживаются — §2)",
                    facts.count, vendor_txt
                ),
                p => format!(
                    "gpu.autodetect=true → пресет {} (ускорителей: {}, вендоры: {})",
                    p.as_str(),
                    facts.count,
                    vendor_txt
                ),
            });
        }
        None
    }

    /// Строка о бюджете для `hdsw llm-host status` / логов (точные цифры).
    pub fn budget_note(&self) -> String {
        format!(
            "резерв {} МиБ, вычет на чужих {} МиБ, cap {}",
            self.reserve_mb,
            self.external_vram_mb,
            self.vram_budget_mb
                .map(|v| format!("{v} МиБ"))
                .unwrap_or_else(|| "не задан (берём NVML как есть)".to_string())
        )
    }
}

/// Разобрать секцию `gpu.*` (M6 §3.1/§3.4, §A4) поверх [`GpuConfig::default`].
///
/// Кривые записи `gpu.devices` и неизвестные значения не игнорируются молча, а
/// попадают в `warnings` (их печатают `hdsw check` и `hds-llama-tools`: `llm_host_plan`).
pub(super) fn parse_gpu(root: &Value, warnings: &mut Vec<String>) -> GpuConfig {
    let mut gpu = GpuConfig::default();
    if let Some(v) = dig_i64(root, "gpu.device_index") {
        gpu.device_index = v as i32;
    }
    // M6 §3.1: раскладка ролей по картам (`gpu.devices: [{index, roles}]`).
    // Неизвестные имена ролей и кривые записи — не молча: предупреждение с номером
    // записи; битые записи пропускаются (остаток раскладки продолжает работать).
    if let Some(list) = dig(root, "gpu.devices").and_then(|v| v.as_sequence()) {
        for (i, item) in list.iter().enumerate() {
            let index = item.get("index").and_then(|v| v.as_i64());
            let roles: Vec<String> = item
                .get("roles")
                .and_then(|v| v.as_sequence())
                .map(|seq| {
                    seq.iter()
                        .filter_map(|r| r.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            match index {
                Some(ix) if ix >= 0 && !roles.is_empty() => {
                    for r in &roles {
                        if !ROLES.contains(&r.as_str()) {
                            warnings.push(format!(
                                "gpu.devices[{i}]: неизвестная роль «{r}» — ожидается одна из: {}",
                                ROLES.join(", ")
                            ));
                        }
                    }
                    gpu.devices.push(GpuDeviceAssignment {
                        index: ix as i32,
                        roles,
                    });
                }
                _ => warnings.push(format!(
                    "gpu.devices[{i}]: запись пропущена — нужны поля index (число ≥ 0) \
                     и непустой список roles"
                )),
            }
        }
        if !gpu.devices.is_empty() && gpu.device_index > 0 {
            warnings.push(format!(
                "заданы и gpu.devices, и gpu.device_index={}: раскладка приоритетна для \
                 назначенных ролей, остальные — на карте device_index (компат)",
                gpu.device_index
            ));
        }
    }
    // M6 T4 §3.4: пресеты раскладки и автодетект. Пресет применяется, только если
    // явная `gpu.devices` пуста (она сильнее); автодетект — только если пусты и
    // `devices`, и `preset`.
    if let Some(v) = dig_str(root, "gpu.preset") {
        match GpuPreset::parse(&v) {
            Some(p) => gpu.preset = p,
            None => warnings.push(format!(
                "gpu.preset: неизвестное значение «{v}» — ожидается одно из: none, \
                 nvidia-one, nvidia-n, amd-n, apple (пресет не применён)"
            )),
        }
    }
    if let Some(v) = dig_bool(root, "gpu.autodetect") {
        gpu.autodetect = v;
    }
    if let Some(v) = dig_i64(root, "gpu.n_gpu_layers") {
        gpu.n_gpu_layers = v as i32;
        gpu.n_gpu_layers_set = true;
    }
    if let Some(v) = dig_i64(root, "gpu.reserve_mb") {
        gpu.reserve_mb = v.max(0) as u64;
    }
    if let Some(v) = dig_i64(root, "gpu.vram_budget_mb") {
        gpu.vram_budget_mb = Some(v.max(0) as u64);
    }
    if let Some(v) = dig_i64(root, "gpu.evict_idle_sec") {
        gpu.evict_idle_sec = v.max(0) as u64;
    }
    if let Some(map) = dig(root, "gpu.priorities").and_then(|v| v.as_mapping()) {
        for (k, v) in map {
            if let (Some(name), Some(num)) = (k.as_str(), v.as_i64()) {
                gpu.priorities.insert(name.to_string(), num as i32);
            }
        }
    }
    // A4 шаг 2: политика диспетчера, пауза индексации, чужой вычет и источник VRAM.
    if let Some(v) = dig_str(root, "gpu.policy") {
        let parsed = GpuPolicy::parse(&v);
        if !["query_priority", "indexing_priority", "manual"]
            .contains(&v.trim().to_lowercase().as_str())
        {
            warnings.push(format!(
                "gpu.policy: неизвестное значение «{v}» — используем {}",
                parsed.as_str()
            ));
        }
        gpu.policy = parsed;
    }
    if let Some(v) = dig_bool(root, "gpu.pause_index_on_query") {
        gpu.pause_index_on_query = v;
    }
    if let Some(v) = dig_i64(root, "gpu.external_vram_mb") {
        gpu.external_vram_mb = v.max(0) as u64;
    }
    if let Some(v) = dig_i64(root, "gpu.abandoned_request_sec") {
        gpu.abandoned_request_sec = v.max(0) as u64;
    }
    if let Some(v) = dig_str(root, "gpu.vram_source") {
        match VramSource::parse(&v) {
            Some(src) => {
                if !src.is_trusted() {
                    // R29: `memory_free` движка врёт до +7,7 ГБ — предупреждаем явно
                    warnings.push(
                        "gpu.vram_source: engine — цифры `list_devices` недостоверны (R29); \
                         для бюджета VRAM используйте nvml"
                            .to_string(),
                    );
                }
                gpu.vram_source = src;
            }
            None => warnings.push(format!(
                "gpu.vram_source: неизвестное значение «{v}» — используем nvml (R29)"
            )),
        }
    }
    gpu
}
