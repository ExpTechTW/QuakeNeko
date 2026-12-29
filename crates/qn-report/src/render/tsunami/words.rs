//! Every word the picture prints (Traditional Chinese): the names of the keys of
//! `qn-tsunami`, which the page says in the same words, and the picture's own.

use super::input::{
    TsunamiEquations, TsunamiGiver, TsunamiGroup, TsunamiProvenance, TsunamiReportInput,
};

/// Names of the parameters.
const PARAMETERS: &[(&str, &str)] = &[
    ("name", "事件名稱"),
    ("time", "發震時刻"),
    ("lat", "震央緯度"),
    ("lon", "震央經度"),
    ("depth_km", "震源深度"),
    ("mw", "地震矩規模 Mw"),
    ("mag_type", "規模種類"),
    ("m0", "地震矩 M₀"),
    ("slab", "下方隱沒板塊（Slab2 代碼）"),
    ("slab_depth_km", "此處板塊介面深度"),
    ("slab_strike", "板塊介面走向"),
    ("slab_dip", "板塊介面傾角"),
    ("setting", "地震類型"),
    ("plane", "採用的斷層面"),
    ("strike", "走向"),
    ("dip", "傾角"),
    ("rake", "滑移角"),
    ("other_strike", "另一節面走向"),
    ("other_dip", "另一節面傾角"),
    ("other_rake", "另一節面滑移角"),
    ("reference", "座標對應的斷層位置"),
    ("water_depth_km", "震央處水深"),
    ("depth_datum", "震源深度起算面"),
    ("scaling", "斷層尺度關係式"),
    ("rigidity_gpa", "剪力模數 μ"),
    ("length_km", "斷層長度 L"),
    ("width_km", "斷層寬度 W"),
    ("area_km2", "斷層面積"),
    ("slip_m", "平均滑移量 D"),
    ("fault_mw", "實際斷層的 Mw（μLWD）"),
    ("stress_drop_mpa", "靜態應力降（檢核用）"),
    ("centre_lat", "斷層中心緯度"),
    ("centre_lon", "斷層中心經度"),
    ("centre_depth_km", "斷層中心深度（海底下）"),
    ("top_depth_km", "斷層頂部深度（海底下）"),
    ("bottom_depth_km", "斷層底部深度（海底下）"),
    ("fault_count", "斷層片數"),
    ("slip_distribution", "滑移分布"),
    ("start_s", "開始滑移時間（發震後）"),
    ("rise_s", "滑移持續時間"),
    ("rupture_velocity", "破裂速度"),
    ("elastic_model", "海底變形模式"),
    ("horizontal", "計入斜坡水平位移（Tanioka & Satake）"),
    ("kajiura", "Kajiura 水層濾波"),
    ("bathymetry", "海底地形資料"),
    ("sea_level_m", "加計潮位或海平面變化"),
    ("min_water_m", "海域最淺水深（更淺者改為此值）"),
    ("pond_km2", "小於此面積的封閉水域視為陸地"),
    ("model", "海嘯模式"),
    ("recommended_model", "此區建議模式"),
    ("equations", "控制方程式"),
    ("inundation", "陸地溢淹"),
    ("land_limit_m", "溢淹計算的陸地高度上限"),
    ("coriolis", "科氏力"),
    ("manning", "曼寧粗糙係數"),
    ("min_depth_m", "線性模式最小水深"),
    ("edge", "外側邊界"),
    ("sponge_cells", "海綿層寬度（外層網格格數）"),
    ("detail", "精細度"),
    ("area", "計算範圍"),
    ("coast", "加密海岸範圍"),
    ("grid_area", "第 n 層網格範圍"),
    ("grid_cell", "第 n 層網格間距"),
    ("grid_cells", "第 n 層網格數"),
    ("cells", "網格總數"),
    ("hours", "模擬時間"),
    ("courant", "Courant 數"),
    ("step_s", "外層網格時間步長"),
    ("arrival_m", "初達判定波高"),
    ("gauges", "自訂測點數"),
];

/// Methods and reasons.
const METHODS: &[(&str, &str)] = &[
    ("slab", "取自此處的板塊介面（Slab2）"),
    ("slab_nearby", "取自 300 km 內最近的板塊介面（Slab2）"),
    ("slab_none", "此處沒有已知的板塊介面"),
    ("slab_compare", "以深度與震源機制對照板塊介面判斷"),
    (
        "slab_compare_depth",
        "以深度對照板塊介面判斷（沒有震源機制）",
    ),
    (
        "slab_compare_mechanism",
        "以震源機制對照板塊介面判斷（深度未知）",
    ),
    ("slab_assumed", "深度與震源機制皆未知，假設發生在板塊介面"),
    ("deep_slab", "這麼深的地震只發生在隱沒板塊內部"),
    ("no_hint", "沒有任何依據"),
    (
        "jma_database",
        "依日本氣象廳海嘯資料庫的假設：純逆衝、傾角 45°",
    ),
    ("thrust", "沿板塊介面純逆衝"),
    ("shallow", "淺層地震的常見深度"),
    ("mw_to_m0", "M₀ = 10^(1.5 Mw + 9.1)"),
    ("relation", "由斷層尺度關係式"),
    ("moment_closure", "使 μ·L·W·D 等於地震矩"),
    ("moment_and_shape", "面積由地震矩與滑移量，長寬比由關係式"),
    ("product", "長度 × 寬度"),
    ("fault_sum", "由給定的斷層片加總"),
    ("replaces_mw", "由給定的斷層片加總，取代填寫的規模"),
    ("fault_geometry", "由斷層位置、寬度與傾角"),
    ("circular_crack", "以同面積圓形裂紋計算"),
    ("auxiliary_plane", "由採用的斷層面換算"),
    ("plane_given", "採用輸入的斷層面"),
    ("plane_near_slab", "較接近板塊介面的幾何"),
    ("plane_low_dip", "逆衝：取傾角較小的節面"),
    ("plane_first", "無法分辨兩個節面，取第一個"),
    ("plane_from_slab", "沒有震源機制，直接採用板塊介面"),
    ("plane_assumed", "沒有震源機制，採用假設的斷層面"),
    ("scaling_interface", "板塊介面地震"),
    ("scaling_intraslab", "隱沒板塊內部地震"),
    ("scaling_collision", "臺灣碰撞帶地殼"),
    ("scaling_reverse", "非板塊介面的逆斷層"),
    ("scaling_other", "非逆斷層"),
    ("rigidity_crust", "地殼常用值"),
    ("rigidity_interface", "板塊介面常用值"),
    ("rigidity_slab", "隱沒板塊內部常用值"),
    ("hypocentre_centre", "以震源為斷層中心：破裂方向未知"),
    ("centroid_centre", "以矩心為斷層中心"),
    ("global_depths", "取自全球海底地形（4′）"),
    ("no_data", "資料尚未載入"),
    ("sea_level_datum", "震源深度由海平面起算，計算時扣除水深"),
    ("sea_floor_datum", "缺少水深，震源深度視為由海底起算"),
    ("faults_datum", "給定的斷層片，深度視為由海底起算"),
    ("uniform", "整片斷層同一數值"),
    ("at_once", "整片斷層同時瞬間滑移"),
    ("not_modelled", "計算中未納入"),
    ("usual", "常用值"),
    ("mean_sea_level", "平均海平面，未計潮位"),
    ("of_model", "模式本身的性質"),
    ("fixed", "程式固定值，無法更改"),
    ("radiation_edge", "採輻射邊界，沒有海綿層"),
    ("not_in_model", "此模式沒有這一項"),
    ("one_grid", "只有一層網格，全程採非線性計算，用不到"),
    ("replaced_by_faults", "已改用給定的震源模型"),
    ("after_start", "開始計算後才知道"),
    ("not_given", "未填"),
    ("reach", "由規模與模擬時間內的傳播距離"),
    ("cell_budget", "由精細度與範圍大小"),
    ("nearest_coast", "內建清單中最近的海岸"),
    ("no_coast", "附近沒有內建清單的海岸，或此精細度只用一層網格"),
    ("of_magnitude", "由規模決定"),
    ("crossing_time", "穿越範圍所需時間再加一小時"),
    ("step_from_depth", "由 Courant 數與最大水深"),
    ("step_given", "已指定時間步長，用不到"),
    ("scheme", "此數值方法的常用值"),
    ("total", "所有網格加總"),
    ("japan_tunami", "日本：防災評估慣用 TUNAMI"),
    ("taiwan_comcot", "臺灣：研究上廣泛使用 COMCOT"),
    ("new_zealand_comcot", "紐西蘭：GNS 開發並使用 COMCOT"),
    ("north_america_geoclaw", "美國西岸：危害評估採用 GeoClaw"),
    (
        "pacific_most",
        "阿拉斯加、夏威夷與太平洋：NOAA 預報使用 MOST",
    ),
    ("europe_hysea", "地中海與東北大西洋：預警中心使用 HySEA"),
    ("caribbean_hysea", "加勒比海：危害評估採用 HySEA"),
    (
        "indian_ocean_easywave",
        "印度洋：easyWave 源自 GITEWS 預警系統",
    ),
    ("taiwan_trend", "臺灣山脈與主要逆斷層的走向，向東傾斜"),
    ("elsewhere_tunami", "沒有地區慣例，採用通用的非線性模式"),
];

/// Cautions; `{n:d}` is the n-th value with `d` decimals.
const CAUTIONS: &[(&str, &str)] = &[
    (
        "mechanism_assumed",
        "未提供震源機制，假設傾角 {0:0}°、滑移角 {1:0}°；實際機制不同時結果會差很多。",
    ),
    (
        "strike_assumed",
        "走向沒有依據，暫取 {0:0}°；走向決定海嘯能量的方向。",
    ),
    ("depth_assumed", "未提供深度，假設為 {0:0} km。"),
    ("top_shifted", "斷層頂部會高出海底，已整片下移 {0:1} km。"),
    (
        "plane_ambiguous",
        "無法判斷是哪個節面破裂，建議另一個節面也計算一次。",
    ),
    (
        "depth_held",
        "定位時深度固定在 {0:0} km，並非解算結果，不能當作量測值。",
    ),
    (
        "magnitude_type",
        "規模 {0:1} 不是地震矩規模（見「規模種類」），在此暫代 Mw。",
    ),
    ("magnitude_small", "Mw 6.5 以下的地震很少引發可觀測的海嘯。"),
    ("deep_source", "深度 {0:0} km，海底幾乎不會變形。"),
    (
        "hardly_any_water",
        "海面初始變動不到 1 cm，不會有可觀測的海嘯。",
    ),
    (
        "strike_slip",
        "以走滑為主，海底抬升很小，結果受海底坡度影響。",
    ),
    (
        "scaling_range",
        "Mw {0:1} 超出關係式的適用範圍（{1:1}–{2:1}）。",
    ),
    (
        "moment_mismatch",
        "斷層尺寸與滑移量相當於 Mw {1:2}，與 Mw {0:2} 不符；計算以尺寸與滑移量為準。",
    ),
    (
        "stress_drop",
        "應力降 {0:1} MPa 不尋常，請檢查長度、寬度與滑移量。",
    ),
    (
        "position_assumed",
        "以震源作為斷層中心；實際破裂可能偏向一側，最多差 {0:0} km。",
    ),
    (
        "uniform_slip",
        "採均勻滑移。這種規模的實際滑移並不均勻，震源附近的海岸波高可能差兩倍以上。",
    ),
    (
        "slip_times_rounded",
        "斷層片的破裂時間太多種，{0:0} s 內開始的斷層片併成一組同時滑移。",
    ),
    (
        "dispersion",
        "約 {0:0} km 的波長會頻散；超過約 {1:0} km 後，此模式的首波會偏高。JAGURS 有計入頻散。",
    ),
    (
        "no_inundation",
        "此模式不計算溢淹，海岸視為直壁，波高不是溯上高。",
    ),
    (
        "coarse_source",
        "震源寬度只有 {0:0} 格外層網格，波形解析不足。",
    ),
    (
        "grid_coarsened",
        "範圍很大，為縮短計算，網格放大為 {0:0}″。",
    ),
    (
        "coast_resolution",
        "最細網格寬 {0:0} m，無法解析港灣、河口與溯上。",
    ),
    (
        "depth_coarser",
        "網格需要 {0:0}″ 的水深資料，但只取得 {1:0}″：海岸地形比應有的平滑。",
    ),
    (
        "coast_cut",
        "指定的海岸範圍碰到計算範圍邊緣，或太大而無法加密，已裁切或略去；見「加密海岸範圍」。",
    ),
    ("coast_missing", "沒有加密的海岸網格，海岸波高只是粗略值。"),
    (
        "still_rising",
        "{0:0} 個測站的最高水位出現在模擬結束時，之後可能更高；建議延長模擬時間。",
    ),
];

/// Values that are words, by parameter.
const VALUES: &[(&str, &str, &str)] = &[
    ("setting", "interface", "板塊介面"),
    ("setting", "intraslab", "板塊內部（隱沒板塊）"),
    ("setting", "crustal", "地殼"),
    ("setting", "unknown", "不明"),
    ("plane", "given", "提供的節面"),
    ("plane", "other", "另一個節面"),
    ("plane", "slab", "板塊介面"),
    ("plane", "assumed", "假設"),
    ("reference", "centre", "斷層中心"),
    ("reference", "top_centre", "上緣中點"),
    ("reference", "top_corner", "上緣起點角"),
    ("depth_datum", "sea_level", "海平面"),
    ("depth_datum", "sea_floor", "海底"),
    (
        "scaling",
        "strasser_interface",
        "Strasser et al. (2010)，板塊介面",
    ),
    (
        "scaling",
        "strasser_intraslab",
        "Strasser et al. (2010)，板塊內部",
    ),
    (
        "scaling",
        "allen_hayes_interface",
        "Allen & Hayes (2017)，板塊介面",
    ),
    (
        "scaling",
        "allen_hayes_intraslab",
        "Allen & Hayes (2017)，板塊內部",
    ),
    ("scaling", "blaser_reverse", "Blaser et al. (2010)，逆斷層"),
    ("scaling", "murotani", "Murotani et al. (2013)，板塊邊界"),
    (
        "scaling",
        "thingbaijam_interface",
        "Thingbaijam et al. (2017)，板塊介面",
    ),
    (
        "scaling",
        "wells_coppersmith",
        "Wells & Coppersmith (1994)，所有類型",
    ),
    ("scaling", "yen_ma", "Yen & Ma (2011)，臺灣與碰撞帶"),
    ("slip_distribution", "uniform", "均勻"),
    ("slip_distribution", "given_faults", "依給定的斷層片"),
    ("elastic_model", "okada", "Okada（1985）彈性半空間"),
    ("equations", "linear_shallow_water", LINEAR),
    ("equations", "nonlinear_shallow_water", NONLINEAR),
    ("equations", "linear_outside", LINEAR_OUTSIDE),
    ("equations", "boussinesq", BOUSSINESQ),
    ("edge", "radiation", "輻射邊界"),
    ("edge", "sponge", "海綿層"),
    ("detail", "fast", "快速"),
    ("detail", "standard", "標準"),
    ("detail", "fine", "精細"),
    ("model", "tunami_f1", "TUNAMI-F1"),
    ("model", "tunami_n2", "TUNAMI-N2"),
    ("model", "comcot", "COMCOT"),
    ("model", "jagurs", "JAGURS"),
    ("model", "most", "MOST"),
    ("model", "geo_claw", "GeoClaw"),
    ("model", "hy_sea", "Tsunami-HySEA"),
    ("model", "easy_wave", "easyWave"),
];

/// Classes of the height of a coastal zone, m. A class says how high the
/// simulated water is, never a warning.
const ZONE_CLASSES: &[(&str, &str)] = &[
    ("jp_under_0_2", "< 0.2"),
    ("jp_0_2_to_1", "0.2–1"),
    ("jp_1_to_3", "1–3"),
    ("jp_3_to_5", "3–5"),
    ("jp_5_to_10", "5–10"),
    ("jp_over_10", "> 10"),
    ("tw_under_0_3", "< 0.3"),
    ("tw_0_3_to_1", "0.3–1"),
    ("tw_1_to_3", "1–3"),
    ("tw_over_3", "≥ 3"),
];

/// The data sets that come with the program and need a credit, for
/// [`TsunamiReportInput::credits`].
pub const CREDITS: [&str; 5] = [
    "板塊介面：Slab2，Hayes et al. (2018)，USGS",
    "日本海岸分區：日本氣象廳津波預報區",
    "臺灣海岸分區：中央氣象署海嘯警戒分區",
    "潮位站：IOC/UNESCO Sea Level Station Monitoring Facility，日本氣象廳",
    "深海測站（DART）：NOAA National Data Buoy Center",
];

const LINEAR: &str = "線性淺水波";
const NONLINEAR: &str = "非線性淺水波";
const LINEAR_OUTSIDE: &str = "外層線性、內層非線性淺水波";
const BOUSSINESQ: &str = "Boussinesq 頻散波";

fn find(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|&(_, w)| w)
}

/// The name of a parameter; `None` for a key the picture does not know, which it
/// prints as it is.
pub fn parameter(key: &str) -> Option<&'static str> {
    find(PARAMETERS, key)
}

/// The words of a method or a reason.
pub fn method(key: &str) -> Option<&'static str> {
    find(METHODS, key)
}

/// The limits of a class of coastal zones, m.
pub fn zone_class(key: &str) -> Option<&'static str> {
    find(ZONE_CLASSES, key)
}

/// The word for the value `word` of the parameter `key`.
pub fn value(key: &str, word: &str) -> Option<&'static str> {
    let key = if key == "recommended_model" {
        "model"
    } else {
        key
    };
    VALUES
        .iter()
        .find(|(k, w, _)| *k == key && *w == word)
        .map(|&(.., text)| text)
}

/// The sentence of a caution with its numbers.
pub fn caution(key: &str, values: &[f64]) -> Option<String> {
    let template = find(CAUTIONS, key)?;
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        let (slot, after) = after.split_once('}')?;
        let (index, decimals) = slot.split_once(':')?;
        let v = values.get(index.parse::<usize>().ok()?)?;
        out.push_str(before);
        out.push_str(&number(*v, decimals.parse().ok()?));
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

// =============================================================================
// Numbers
// =============================================================================

/// `v` with a true minus and `—` when it is no number.
pub(super) fn number(v: f64, decimals: usize) -> String {
    if !v.is_finite() {
        return NONE.into();
    }
    let text = format!("{:.decimals$}", v.abs());
    if v < 0.0 && text.chars().any(|c| ('1'..='9').contains(&c)) {
        format!("−{text}")
    } else {
        text
    }
}

/// A height or a speed with about three figures: `41.2`, `1.23`, `0.12`, `0.012`.
pub(super) fn figures(v: f64) -> String {
    let decimals = match v.abs() {
        a if a >= 10.0 => 1,
        a if a >= 0.1 => 2,
        _ => 3,
    };
    number(v, decimals)
}

/// As [`figures`] with a plus.
pub(super) fn signed(v: f64) -> String {
    let text = figures(v);
    if v > 0.0 { format!("+{text}") } else { text }
}

/// `3.98×10²²`.
pub(super) fn power(v: f64, decimals: usize) -> String {
    if !(v.is_finite() && v != 0.0) {
        return number(v, 0);
    }
    let mut exponent = v.abs().log10().floor() as i32;
    let mut mantissa = v / 10f64.powi(exponent);
    if format!("{:.decimals$}", mantissa.abs()).starts_with("10") {
        mantissa /= 10.0;
        exponent += 1;
    }
    let raised: String = exponent
        .to_string()
        .chars()
        .map(|c| match c {
            '-' => '⁻',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            d => char::from_u32(0x2070 + (d as u32 - '0' as u32)).unwrap_or(d),
        })
        .collect();
    format!("{}×10{raised}", number(mantissa, decimals))
}

/// `1234567` as `1,234,567`.
pub(super) fn grouped(v: u64) -> String {
    let digits = v.to_string();
    let mut out = String::new();
    for (k, c) in digits.chars().enumerate() {
        if k > 0 && (digits.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A time after the origin: `45 秒`, `26 分`, `1 時 05 分`, `24 時`.
pub(super) fn after(seconds: f64) -> String {
    if !seconds.is_finite() {
        return NONE.into();
    }
    if seconds.abs() < 60.0 {
        return format!("{} 秒", number(seconds, 0));
    }
    let minutes = (seconds / 60.0).round() as i64;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} 分"),
        (h, 0) => format!("{h} 時"),
        (h, m) => format!("{h} 時 {m:02} 分"),
    }
}

/// A first arrival: the water of the source moves at once.
pub(super) fn arrives(seconds: f64) -> String {
    if seconds < 30.0 {
        AT_SOURCE.into()
    } else {
        format!("{}後", after(seconds))
    }
}

/// How long a computation took: `38 秒`, `0.8 秒`, `3 分 05 秒`.
pub(super) fn took(seconds: f64) -> String {
    if seconds < 10.0 {
        return format!("{} 秒", number(seconds, 1));
    }
    let s = seconds.round() as i64;
    if s < 60 {
        format!("{s} 秒")
    } else {
        format!("{} 分 {:02} 秒", s / 60, s % 60)
    }
}

/// `38.103°N`, `170.250°W`.
pub(super) fn place(lat: f64, lon: f64, decimals: usize) -> String {
    let lon = super::view::near(lon, 0.0);
    format!(
        "{:.decimals$}°{}，{:.decimals$}°{}",
        lat.abs(),
        if lat < 0.0 { 'S' } else { 'N' },
        lon.abs(),
        if lon < 0.0 { 'W' } else { 'E' }
    )
}

/// `（UTC+8）`-style name of the zone: `UTC+8`, `UTC−3:30`, `UTC`.
pub(super) fn zone(offset_s: i32) -> String {
    let minutes = offset_s / 60;
    if minutes == 0 {
        return "UTC".into();
    }
    let sign = if minutes < 0 { '−' } else { '+' };
    match (minutes.abs() / 60, minutes.abs() % 60) {
        (h, 0) => format!("UTC{sign}{h}"),
        (h, m) => format!("UTC{sign}{h}:{m:02}"),
    }
}

/// A cell size: `4′`, `30″`.
pub(super) fn cell(per_degree: u32) -> String {
    let seconds = 3600.0 / f64::from(per_degree.max(1));
    let trim = |v: f64| {
        let t = format!("{v:.2}");
        t.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    if seconds >= 60.0 {
        format!("{}′", trim(seconds / 60.0))
    } else {
        format!("{}″", trim(seconds))
    }
}

/// A round knot of a scale: `0.05`, `3`, `20`.
pub(super) fn knot(v: f64) -> String {
    format!("{v}")
}

// =============================================================================
// The picture's own words
// =============================================================================

pub(super) const NONE: &str = "—";
pub(super) const SEP: &str = " · ";
pub(super) const TITLE: &str = "海嘯模擬";
pub(super) const REPORT: &str = "海嘯模擬報告";
pub(super) const NOT_OFFICIAL: &str = "模擬結果，非官方海嘯警報";
pub(super) const UNNAMED: &str = "未命名地震";
pub(super) const YES: &str = "是";
pub(super) const NO: &str = "否";

pub(super) const ORIGIN_TIME: &str = "發震時刻";
pub(super) const NO_GRIDS: &str = "模擬沒有網格結果，無法產生海嘯模擬圖";
pub(super) const BAD_GRID: &str = "網格結果不完整，無法產生海嘯模擬圖";
pub(super) const NO_PLACE: &str = "沒有震央座標，無法產生海嘯模擬圖";
pub(super) const NO_TIME: &str = "未填寫";
pub(super) const NO_TIME_NOTE: &str = "以下時間都以地震後多久表示";
pub(super) const EPICENTRE: &str = "震央";
pub(super) const DEPTH: &str = "震源深度";
pub(super) const MAGNITUDE: &str = "地震矩規模";
pub(super) const MODEL: &str = "海嘯模式";
pub(super) const FAULT: &str = "斷層";
pub(super) const DURATION: &str = "模擬時間";
pub(super) const HIGHEST_SEA: &str = "海面最大波高";
pub(super) const HIGHEST_COAST: &str = "沿岸最大波高";
pub(super) const FIRST_ARRIVAL: &str = "沿岸最早到達";
pub(super) const AT_SOURCE: &str = "震源區內";
pub(super) const NO_COAST: &str = "沒有沿岸結果";
pub(super) const NOT_REACHED: &str = "模擬時間內未到達";

pub(super) const MAIN_MAP: &str = "最大波高與首波到時";
pub(super) const UPLIFT: &str = "海底垂直變位";
pub(super) const INITIAL: &str = "初始海面高度";
pub(super) const ARRIVAL: &str = "首波到達時間";
pub(super) const SPEED: &str = "最大流速";
pub(super) const COAST: &str = "重點海岸最大波高";

pub(super) const KEY_HEIGHT: &str = "海面最大波高 (m)";
pub(super) const KEY_COAST: &str = "沿岸波高 (m)";
pub(super) const KEY_COAST_NOTE: &str = "以格林定律換算至水深 1 m";
pub(super) const KEY_COAST_FLOODED: &str = "海岸格點的最高水面，水深 10 m 以內";
pub(super) const KEY_UPLIFT: &str = "垂直變位 (m)，向上為正";
pub(super) const KEY_INITIAL: &str = "相對靜水面的高度 (m)";
pub(super) const KEY_ARRIVAL: &str = "地震後時間（時:分）";
pub(super) const KEY_SPEED: &str = "最大流速 (m/s)";
pub(super) const KEY_NOTE: &str = "刻度固定，各次模擬同色即同高；刻度間為對數內插";
pub(super) const KEY_NOTE_SMALL: &str = "小浪刻度，與標準刻度不同；刻度間為對數內插";
pub(super) const KEY_NOTE_SPEED: &str = "刻度固定；刻度間為對數內插";
pub(super) const KEY_NOTE_ARRIVAL: &str = "無色：未到達、陸地或範圍外";
pub(super) const ISOCHRONE: &str = "首波到時等時線";
pub(super) const FAULT_TOP: &str = "斷層範圍（三角形側為上緣，指向傾斜方向）";
pub(super) const FAULTS_TOP: &str = "斷層片（粗線為上緣）";
pub(super) const HYPOCENTRE: &str = "震央";
pub(super) const GAUGE: &str = "測站（編號同「測站水位歷線」）";
pub(super) const GAUGE_PLAIN: &str = "測站（未繪歷線）";
pub(super) const GRID_OUTLINE: &str = "網格範圍與格距";
pub(super) const HIGHEST_PLACE: &str = "沿岸最大處";
pub(super) const MECHANISM: &str = "震源機制（下半球）";

pub(super) const ZONES: &str = "海岸分區波高與到時";
pub(super) const NO_ZONES: &str = "計算範圍內沒有海岸分區的結果。";
pub(super) const COL_ZONE: &str = "海岸分區";
pub(super) const COL_HEIGHT: &str = "分區波高 (m)";
pub(super) const COL_MEAN: &str = "平均 (m)";
pub(super) const COL_MAX: &str = "最大 (m)";
pub(super) const COL_CLASS: &str = "分級 (m)";
pub(super) const COL_ARRIVAL: &str = "首波到達";
pub(super) const COL_PLACE: &str = "最大處";
pub(super) const COL_POINTS: &str = "格點";

pub(super) const GAUGES: &str = "測站水位歷線";
pub(super) const NO_GAUGES: &str = "計算範圍內沒有測站，也沒有自訂測點，因此沒有水位歷線。";
pub(super) const GAUGE_AXES: &str =
    "縱軸：扣除地面升降後的水位變化 (m)，各圖刻度不同；橫軸：地震後時間";
pub(super) const ARRIVES: &str = "到達";
pub(super) const HIGHEST: &str = "最大";
pub(super) const LOWEST: &str = "最低";
pub(super) const NO_ARRIVAL: &str = "未到達";
pub(super) const NO_SERIES: &str = "沒有水位資料";

pub(super) const PARAMETERS_TITLE: &str = "所有參數";
pub(super) const NOT_FILLED: &str = "未填寫";
pub(super) const COL_PARAMETER: &str = "參數";
pub(super) const COL_VALUE: &str = "數值";
pub(super) const COL_SOURCE: &str = "來源";
pub(super) const COL_METHOD: &str = "方法或理由";
pub(super) const CONTINUED: &str = "（續）";
pub(super) const NO_PARAMETERS: &str = "模擬沒有提供參數清單。";

pub(super) const CAUTIONS_TITLE: &str = "判讀注意";
pub(super) const LIMITS_TITLE: &str = "模式的限制";
pub(super) const DIAGNOSTICS: &str = "計算診斷";
pub(super) const SOURCES: &str = "資料來源";
pub(super) const METHOD_TITLE: &str = "計算方法與引用";
pub(super) const OWN_CODE: &str = "本圖由 QuakeNeko 自行撰寫的程式計算，依上列文獻的公式實作，不是原模式的程式，也不代表原作者或其機構的結果。";
pub(super) const CITE: &str =
    "引用此結果時，請寫明「QuakeNeko 依該模式數值方法的自有實作」與版本，並引用上列文獻。";
pub(super) const BASEMAP: &str = "底圖：ExpTech Studio（海岸線取自 Natural Earth）";
pub(super) const NO_BATHYMETRY: &str = "海底地形：來源未提供";

/// What the key says about its knots.
pub(super) fn knots_note(knots: &[f64; 8]) -> &'static str {
    if *knots == super::colour::SMALL_KNOTS {
        KEY_NOTE_SMALL
    } else {
        KEY_NOTE
    }
}

pub(super) fn group(g: TsunamiGroup) -> &'static str {
    match g {
        TsunamiGroup::Event => "地震",
        TsunamiGroup::Fault => "斷層",
        TsunamiGroup::SeaFloor => "海底與海面",
        TsunamiGroup::Model => "海嘯模式",
        TsunamiGroup::Grid => "範圍、網格與時間",
        TsunamiGroup::Output => "輸出",
    }
}

pub(super) fn equations(e: TsunamiEquations) -> &'static str {
    match e {
        TsunamiEquations::LinearShallowWater => LINEAR,
        TsunamiEquations::NonlinearShallowWater => NONLINEAR,
        TsunamiEquations::LinearOutside => LINEAR_OUTSIDE,
        TsunamiEquations::Boussinesq => BOUSSINESQ,
    }
}

pub(super) fn country(code: &str) -> &str {
    match code {
        "TW" => "臺灣",
        "JP" => "日本",
        "US" => "美國",
        "NZ" => "紐西蘭",
        "AU" => "澳洲",
        "ES" => "西班牙",
        "DE" => "德國",
        "PH" => "菲律賓",
        "CN" => "中國",
        "KR" => "韓國",
        "RU" => "俄羅斯",
        "ID" => "印尼",
        "CL" => "智利",
        "PE" => "祕魯",
        "MX" => "墨西哥",
        "CA" => "加拿大",
        "VN" => "越南",
        "HK" => "香港",
        "IT" => "義大利",
        "GR" => "希臘",
        "TR" => "土耳其",
        "PT" => "葡萄牙",
        other => other,
    }
}

/// What a value is, in one word.
pub(super) fn provenance(p: TsunamiProvenance) -> &'static str {
    match p {
        TsunamiProvenance::Entered => "填寫",
        TsunamiProvenance::Event(_) => "事件解算",
        TsunamiProvenance::Derived => "推導",
        TsunamiProvenance::Default => "預設",
        TsunamiProvenance::Assumed => "假設",
        TsunamiProvenance::Missing => "本次未使用",
        TsunamiProvenance::Unused => "此模式不使用",
    }
}

/// What the word means, for the line above the table.
pub(super) fn provenance_note(p: TsunamiProvenance) -> &'static str {
    match p {
        TsunamiProvenance::Entered => "使用者填入",
        TsunamiProvenance::Event(_) => "來自地震事件的定位或反演",
        TsunamiProvenance::Derived => "由其他數值計算",
        TsunamiProvenance::Default => "採常用值",
        TsunamiProvenance::Assumed => "沒有依據，會影響結果",
        TsunamiProvenance::Missing => "沒有值，不影響計算",
        TsunamiProvenance::Unused => "有值，但此模式不用",
    }
}

pub(super) fn giver(g: TsunamiGiver) -> &'static str {
    match g {
        TsunamiGiver::Hypocentre => "定位震源",
        TsunamiGiver::HeldDepth => "定位時固定的深度",
        TsunamiGiver::Magnitude => "事件規模",
        TsunamiGiver::Cmt => "矩張量（CMT）",
        TsunamiGiver::WPhase => "W 相位解",
    }
}

/// `未填寫 23 項，其中假設 4 項`.
pub(super) fn count(missing: usize, assumed: usize) -> String {
    match (missing, assumed) {
        (0, _) => "所有參數都已填寫".into(),
        (m, 0) => format!("未填寫 {m} 項，其中沒有假設值"),
        (m, a) => format!("未填寫 {m} 項，其中假設 {a} 項"),
    }
}

/// `共 52 項：填寫 6、事件解算 4`.
pub(super) fn total(all: usize, entered: usize, event: usize) -> String {
    format!("共 {all} 項：填寫 {entered} 項，事件解算 {event} 項")
}

pub(super) fn cautions_count(n: usize) -> String {
    format!("判讀注意 {n} 項，見「{CAUTIONS_TITLE}」")
}

/// The limits that hold for every run, and those of this model.
pub(super) fn limits(input: &TsunamiReportInput<'_>) -> Vec<String> {
    let finest = input.grids.iter().max_by_key(|g| g.cells_per_degree);
    let mut out = Vec::new();
    out.push(match input.model.equations {
        TsunamiEquations::Boussinesq => {
            "以長波理論加上 Boussinesq 頻散項計算；波長比水深短的波、碎波與港內共振不在計算內。"
                .into()
        }
        TsunamiEquations::LinearOutside => {
            "外層網格的長波計算含頻散，內層網格不含；短波長的波、碎波與港內共振不在計算內。".into()
        }
        _ => "以長波理論計算，不含頻散；短波長的波、碎波與港內共振不在計算內，遠處的首波可能偏高。"
            .into(),
    });
    if let Some(g) = finest {
        let lat = (g.south + g.north) * 0.5;
        let km = 111.195 * (g.east - g.west) / g.nx.max(1) as f64 * lat.to_radians().cos();
        out.push(format!(
            "最細網格為 {}（約 {} km）；比它小的港灣、堤防與河口沒有解析，實際波高可能明顯不同。",
            cell(g.cells_per_degree),
            number(km, if km < 1.0 { 2 } else { 1 })
        ));
    }
    let tide = input
        .parameters
        .iter()
        .find(|p| p.key == "sea_level_m")
        .and_then(|p| match p.value {
            super::TsunamiValue::Number(v) => Some(v),
            _ => None,
        })
        .unwrap_or(0.0);
    out.push(if tide == 0.0 {
        "以平均海平面計算，沒有加計潮位；滿潮時的水面會更高。".into()
    } else {
        format!(
            "靜水面已加計 {} m；其餘波高都相對於這個水面。",
            number(tide, 2)
        )
    });
    out.push(if input.model.inundation {
        "陸地會被淹沒，但溢淹範圍受網格與地形資料精度限制，不能用來規劃避難。".into()
    } else {
        "陸地不會被淹沒，海岸視為直壁。".into()
    });
    out.push(if input.model.inundation {
        "沿岸波高：水深 10 m 以內的海岸格點直接取最高水面；較深的格點以格林定律換算至水深 10 m（格點水深最多計 50 m）。不是溯上高。".into()
    } else {
        "沿岸波高：海岸格點的最高水面以格林定律換算至水深 1 m（格點水深最多計 50 m）。不是溯上高。".into()
    });
    out.push(
        "斷層為矩形、滑移均勻（給定多片斷層時每片均勻）；實際滑移不均勻，近場波高可能差兩倍以上。"
            .into(),
    );
    if !input.model.friction {
        out.push("此模式沒有底床摩擦，淺水處的波高與後續波可能偏高。".into());
    }
    out.push("首波不一定最大；後續波可能更高，並持續數小時以上。".into());
    out
}

/// How the height of a zone comes about, for the line under the table.
pub(super) const ZONE_NOTE: &str = "分區波高：海岸格點波高的平均加兩倍標準差，先去除高於平均加三倍標準差的極端值，且不超過其餘格點的最大值（日本氣象廳對遠地海嘯採類似做法）。最大、平均與最大處則取全部海岸格點。分級依分區波高：日本以 0.2、1、3、5、10 m 分界，臺灣以 0.3、1、3 m 分界，只表示模擬的水有多高。";

/// Credit line of a bathymetry data set.
pub(super) fn bathymetry(name: &str, per_degree: u32) -> String {
    let spacing = if per_degree > 0 {
        format!("，資料格距 {}", cell(per_degree))
    } else {
        String::new()
    };
    let name = if name == "GEBCO 2026" { GEBCO } else { name };
    format!("海底地形：{name}{spacing}")
}

const GEBCO: &str = "GEBCO Compilation Group (2026) GEBCO 2026 Grid, \
    doi:10.5285/4f68d5c7-45eb-f999-e063-7086abc036fa（不得用於航行）";

/// Which depths a grid had to do without; `number` counts from 1.
pub(super) fn coarser(number: usize, wanted: u32, had: u32, problem: &str) -> String {
    let why = if problem.is_empty() {
        String::new()
    } else {
        format!("：{problem}")
    };
    format!(
        "第 {number} 層網格需要 {} 的水深，只取得 {}{why}",
        cell(wanted),
        cell(had)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_well() {
        assert_eq!(number(-0.004, 2), "0.00");
        assert_eq!(number(-1.26, 1), "−1.3");
        assert_eq!(number(f64::NAN, 1), "—");
        assert_eq!(
            [41.23, 1.234, 0.1234, 0.0123, 0.0004].map(figures),
            ["41.2", "1.23", "0.12", "0.012", "0.000"]
        );
        assert_eq!(power(3.981e22, 2), "3.98×10²²");
        assert_eq!(power(9.999e14, 1), "1.0×10¹⁵");
        assert_eq!(power(-2.5e-7, 1), "−2.5×10⁻⁷");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(999), "999");
    }

    #[test]
    fn times_read_well() {
        assert_eq!(
            [45.0, 1_560.0, 3_600.0, 3_899.0, 86_400.0].map(after),
            ["45 秒", "26 分", "1 時", "1 時 05 分", "24 時"]
        );
        assert_eq!(
            [0.84, 38.2, 185.0].map(took),
            ["0.8 秒", "38 秒", "3 分 05 秒"]
        );
        assert_eq!([28_800, 0, -12_600].map(zone), ["UTC+8", "UTC", "UTC−3:30"]);
        assert_eq!(place(-33.5, 190.25, 2), "33.50°S，169.75°W");
        assert_eq!([15, 60, 120, 240].map(cell), ["4′", "1′", "30″", "15″"]);
    }

    #[test]
    fn a_caution_has_its_numbers() {
        assert_eq!(
            caution("scaling_range", &[9.5, 6.0, 9.2]).as_deref(),
            Some("Mw 9.5 超出關係式的適用範圍（6.0–9.2）。")
        );
        assert_eq!(
            caution("scaling_range", &[9.5]),
            None,
            "a number is missing"
        );
        assert_eq!(caution("no such key", &[]), None);
        for (key, _) in CAUTIONS {
            let text = caution(key, &[1.0, 2.0, 3.0]).expect("a sentence");
            assert!(!text.contains(['{', '}']), "{text}");
        }
    }

    #[test]
    fn keys_have_one_word_each() {
        for table in [PARAMETERS, METHODS, CAUTIONS] {
            for (k, w) in table {
                assert_eq!(table.iter().filter(|(o, _)| o == k).count(), 1, "{k}");
                assert!(!w.is_empty());
            }
        }
        assert_eq!(value("recommended_model", "comcot"), Some("COMCOT"));
        assert_eq!(value("plane", "slab"), Some("板塊介面"));
        assert_eq!(value("plane", "radiation"), None);
    }

    /// Every character of the picture's words is in the regular face, and those
    /// of titles in one of the bold ones.
    #[test]
    fn the_fonts_have_every_character() {
        let fonts = super::super::tests::fonts();
        let sources = [
            include_str!("words.rs"),
            include_str!("map.rs"),
            include_str!("sections.rs"),
        ];
        let mut missing: std::collections::BTreeSet<char> = std::collections::BTreeSet::new();
        // Units and powers, which are no literals here.
        let more = "0123456789⁰⁴⁵⁶⁷⁸⁹⁻⅓−″′μ₀";
        for ch in sources
            .iter()
            .flat_map(|s| s.chars())
            .chain(more.chars())
            // Those are drawn from plain ones.
            .filter(|c| !c.is_whitespace() && super::super::canvas::script(*c).is_none())
        {
            if !fonts.covers(crate::text::Weight::Regular, ch) {
                missing.insert(ch);
            }
        }
        assert!(missing.is_empty(), "the regular face lacks {missing:?}");
    }
}
