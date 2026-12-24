//! Pestaña «Horarios»: apertura y cierre de los mercados mundiales en hora de
//! Madrid, con conversión automática de zona horaria y horario de verano.

use std::time::Duration as StdDuration;

use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Utc, Weekday,
};
use chrono_tz::{Europe::Madrid, Tz};
use eframe::egui::{self, RichText, Stroke, Ui};

use crate::format::fmt_hm;
use crate::theme::Palette;

/// Zona geográfica usada para agrupar los mercados en la pestaña.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Europe,
    America,
    AsiaPacific,
    AfricaMiddleEast,
}

impl Region {
    /// Orden de presentación: Europa primero (con Madrid a la cabeza).
    pub const ALL: [Region; 4] = [
        Region::Europe,
        Region::America,
        Region::AsiaPacific,
        Region::AfricaMiddleEast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Region::Europe => "Europa",
            Region::America => "América",
            Region::AsiaPacific => "Asia y Pacífico",
            Region::AfricaMiddleEast => "África y Oriente Medio",
        }
    }
}

/// Tramo de negociación en hora local de la bolsa. Un mercado con pausa de
/// mediodía declara dos tramos.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    pub open: (u32, u32),
    pub close: (u32, u32),
}

const fn s(open: (u32, u32), close: (u32, u32)) -> Session {
    Session { open, close }
}

/// Días de negociación (bit 0 = lunes … bit 6 = domingo).
const MON_FRI: u8 = 0b0001_1111;
const SUN_THU: u8 = 0b0100_1111;

#[derive(Debug, Clone, Copy)]
pub struct Market {
    pub name: &'static str,
    pub exchange: &'static str,
    pub region: Region,
    pub tz: Tz,
    pub sessions: &'static [Session],
    /// Máscara de días de negociación (bit 0 = lunes).
    pub days: u8,
    /// Aclaración breve que se muestra junto al nombre de la bolsa.
    pub note: &'static str,
}

impl Market {
    fn operates_on(&self, date: NaiveDate) -> bool {
        self.days & (1u8 << date.weekday().num_days_from_monday()) != 0
    }
}

/// Mercados incluidos en la pestaña, con su sesión regular publicada por cada
/// bolsa. Los horarios son la referencia habitual (sin festivos ni subastas
/// extraordinarias).
pub const MARKETS: &[Market] = &[
    // ------------------------------------------------------------------ Europa
    Market {
        name: "Madrid",
        exchange: "BME · IBEX 35",
        region: Region::Europe,
        tz: chrono_tz::Europe::Madrid,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "Mercado continuo",
    },
    Market {
        name: "Londres",
        exchange: "LSE · FTSE 100",
        region: Region::Europe,
        tz: chrono_tz::Europe::London,
        sessions: &[s((8, 0), (16, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Fráncfort",
        exchange: "Deutsche Börse · Xetra",
        region: Region::Europe,
        tz: chrono_tz::Europe::Berlin,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "París",
        exchange: "Euronext Paris · CAC 40",
        region: Region::Europe,
        tz: chrono_tz::Europe::Paris,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Ámsterdam",
        exchange: "Euronext Amsterdam · AEX",
        region: Region::Europe,
        tz: chrono_tz::Europe::Amsterdam,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Bruselas",
        exchange: "Euronext Brussels · BEL 20",
        region: Region::Europe,
        tz: chrono_tz::Europe::Brussels,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Lisboa",
        exchange: "Euronext Lisbon · PSI 20",
        region: Region::Europe,
        tz: chrono_tz::Europe::Lisbon,
        sessions: &[s((8, 0), (16, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Milán",
        exchange: "Borsa Italiana · FTSE MIB",
        region: Region::Europe,
        tz: chrono_tz::Europe::Rome,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Zúrich",
        exchange: "SIX Swiss Exchange · SMI",
        region: Region::Europe,
        tz: chrono_tz::Europe::Zurich,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Viena",
        exchange: "Wiener Börse · ATX",
        region: Region::Europe,
        tz: chrono_tz::Europe::Vienna,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Estocolmo",
        exchange: "Nasdaq Stockholm · OMXS30",
        region: Region::Europe,
        tz: chrono_tz::Europe::Stockholm,
        sessions: &[s((9, 0), (17, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Dublín",
        exchange: "Euronext Dublin · ISEQ 20",
        region: Region::Europe,
        tz: chrono_tz::Europe::Dublin,
        sessions: &[s((8, 0), (16, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Oslo",
        exchange: "Euronext Oslo Børs · OBX",
        region: Region::Europe,
        tz: chrono_tz::Europe::Oslo,
        sessions: &[s((9, 0), (16, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Varsovia",
        exchange: "GPW · WIG20",
        region: Region::Europe,
        tz: chrono_tz::Europe::Warsaw,
        sessions: &[s((9, 0), (17, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Estambul",
        exchange: "Borsa İstanbul · BIST 100",
        region: Region::Europe,
        tz: chrono_tz::Europe::Istanbul,
        sessions: &[s((10, 0), (18, 0))],
        days: MON_FRI,
        note: "",
    },
    // ----------------------------------------------------------------- América
    Market {
        name: "Nueva York",
        exchange: "NYSE · Nasdaq",
        region: Region::America,
        tz: chrono_tz::America::New_York,
        sessions: &[s((9, 30), (16, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Toronto",
        exchange: "TSX · S&P/TSX",
        region: Region::America,
        tz: chrono_tz::America::Toronto,
        sessions: &[s((9, 30), (16, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Chicago",
        exchange: "CME · CBOT",
        region: Region::America,
        tz: chrono_tz::America::Chicago,
        sessions: &[s((8, 30), (15, 0))],
        days: MON_FRI,
        note: "Futuros · RTH",
    },
    Market {
        name: "Ciudad de México",
        exchange: "BMV · S&P/BMV IPC",
        region: Region::America,
        tz: chrono_tz::America::Mexico_City,
        sessions: &[s((8, 30), (15, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "São Paulo",
        exchange: "B3 · Ibovespa",
        region: Region::America,
        tz: chrono_tz::America::Sao_Paulo,
        sessions: &[s((10, 0), (17, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Buenos Aires",
        exchange: "BYMA · S&P Merval",
        region: Region::America,
        tz: chrono_tz::America::Argentina::Buenos_Aires,
        sessions: &[s((11, 0), (17, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Santiago",
        exchange: "Bolsa de Santiago · IPSA",
        region: Region::America,
        tz: chrono_tz::America::Santiago,
        sessions: &[s((9, 30), (16, 0))],
        days: MON_FRI,
        note: "",
    },
    // ---------------------------------------------------------- Asia y Pacífico
    Market {
        name: "Tokio",
        exchange: "JPX · Nikkei 225",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Tokyo,
        sessions: &[s((9, 0), (11, 30)), s((12, 30), (15, 30))],
        days: MON_FRI,
        note: "Pausa de mediodía",
    },
    Market {
        name: "Hong Kong",
        exchange: "HKEX · Hang Seng",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Hong_Kong,
        sessions: &[s((9, 30), (12, 0)), s((13, 0), (16, 0))],
        days: MON_FRI,
        note: "Pausa de mediodía",
    },
    Market {
        name: "China continental",
        exchange: "SSE · SZSE · BSE",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Shanghai,
        sessions: &[s((9, 30), (11, 30)), s((13, 0), (15, 0))],
        days: MON_FRI,
        note: "Pausa de mediodía",
    },
    Market {
        name: "Taipéi",
        exchange: "TWSE · TAIEX",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Taipei,
        sessions: &[s((9, 0), (13, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Seúl",
        exchange: "KRX · KOSPI",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Seoul,
        sessions: &[s((9, 0), (15, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Singapur",
        exchange: "SGX · Straits Times",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Singapore,
        sessions: &[s((9, 0), (12, 0)), s((13, 0), (17, 0))],
        days: MON_FRI,
        note: "Pausa de mediodía",
    },
    Market {
        name: "Bombay",
        exchange: "NSE · BSE · Sensex",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Kolkata,
        sessions: &[s((9, 15), (15, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Bangkok",
        exchange: "SET · SET 50",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Bangkok,
        sessions: &[s((9, 55), (12, 30)), s((14, 30), (16, 30))],
        days: MON_FRI,
        note: "Pausa de mediodía",
    },
    Market {
        name: "Kuala Lumpur",
        exchange: "Bursa Malaysia · KLCI",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Kuala_Lumpur,
        sessions: &[s((9, 0), (12, 30)), s((14, 30), (17, 0))],
        days: MON_FRI,
        note: "Pausa de mediodía",
    },
    Market {
        name: "Ho Chi Minh",
        exchange: "HOSE · VN-Index",
        region: Region::AsiaPacific,
        tz: chrono_tz::Asia::Ho_Chi_Minh,
        sessions: &[s((9, 0), (11, 30)), s((13, 0), (14, 45))],
        days: MON_FRI,
        note: "Pausa de mediodía",
    },
    Market {
        name: "Sídney",
        exchange: "ASX · S&P/ASX 200",
        region: Region::AsiaPacific,
        tz: chrono_tz::Australia::Sydney,
        sessions: &[s((10, 0), (16, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Auckland",
        exchange: "NZX · NZX 50",
        region: Region::AsiaPacific,
        tz: chrono_tz::Pacific::Auckland,
        sessions: &[s((10, 0), (16, 45))],
        days: MON_FRI,
        note: "",
    },
    // -------------------------------------------------- África y Oriente Medio
    Market {
        name: "Dubái",
        exchange: "DFM · ADX",
        region: Region::AfricaMiddleEast,
        tz: chrono_tz::Asia::Dubai,
        sessions: &[s((10, 0), (15, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Riad",
        exchange: "Tadawul · TASI",
        region: Region::AfricaMiddleEast,
        tz: chrono_tz::Asia::Riyadh,
        sessions: &[s((10, 0), (15, 0))],
        days: SUN_THU,
        note: "Dom–Jue",
    },
    Market {
        name: "El Cairo",
        exchange: "EGX · EGX 30",
        region: Region::AfricaMiddleEast,
        tz: chrono_tz::Africa::Cairo,
        sessions: &[s((10, 0), (14, 30))],
        days: SUN_THU,
        note: "Dom–Jue",
    },
    Market {
        name: "Johannesburgo",
        exchange: "JSE · JSE All Share",
        region: Region::AfricaMiddleEast,
        tz: chrono_tz::Africa::Johannesburg,
        sessions: &[s((9, 0), (17, 0))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Casablanca",
        exchange: "Bourse de Casablanca · MASI",
        region: Region::AfricaMiddleEast,
        tz: chrono_tz::Africa::Casablanca,
        sessions: &[s((9, 30), (15, 30))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Lagos",
        exchange: "NGX · NGX All-Share",
        region: Region::AfricaMiddleEast,
        tz: chrono_tz::Africa::Lagos,
        sessions: &[s((10, 0), (14, 20))],
        days: MON_FRI,
        note: "",
    },
    Market {
        name: "Nairobi",
        exchange: "NSE · NASI",
        region: Region::AfricaMiddleEast,
        tz: chrono_tz::Africa::Nairobi,
        sessions: &[s((9, 30), (15, 0))],
        days: MON_FRI,
        note: "",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarketStatus {
    Open,
    Break,
    Closed,
}

#[derive(Debug, Clone)]
struct MadridSession {
    open: DateTime<Tz>,
    close: DateTime<Tz>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NextKind {
    Open,
    Resume,
    Close,
}

#[derive(Debug, Clone)]
struct NextEvent {
    kind: NextKind,
    at: DateTime<Tz>,
    wait: Duration,
}

#[derive(Debug, Clone)]
struct MarketSnapshot {
    status: MarketStatus,
    /// Día local de la sesión que se muestra (hoy o la próxima sesión).
    target_date: NaiveDate,
    target_is_today: bool,
    madrid_sessions: Vec<MadridSession>,
    local_ranges: String,
    next: Option<NextEvent>,
}

#[derive(Debug, Clone, Copy)]
struct UtcSession {
    local_date: NaiveDate,
    open: DateTime<Utc>,
    close: DateTime<Utc>,
}

const LOOKBACK_DAYS: i64 = 2;
const LOOKAHEAD_DAYS: i64 = 15;

/// Convierte una fecha/hora local de la bolsa a UTC resolviendo también los
/// saltos de horario de verano (horas ambiguas o inexistentes).
fn resolve_local(tz: Tz, date: NaiveDate, (hour, minute): (u32, u32)) -> Option<DateTime<Utc>> {
    let naive = date.and_hms_opt(hour, minute, 0)?;
    let pick = |result: LocalResult<DateTime<Tz>>| match result {
        LocalResult::Single(dt) => Some(dt),
        LocalResult::Ambiguous(a, b) => Some(a.min(b)),
        LocalResult::None => None,
    };
    if let Some(dt) = pick(tz.from_local_datetime(&naive)) {
        return Some(dt.with_timezone(&Utc));
    }
    // Hora inexistente por el salto de horario de verano: primera hora válida.
    pick(tz.from_local_datetime(&(naive + Duration::hours(1)))).map(|dt| dt.with_timezone(&Utc))
}

fn market_snapshot(market: &Market, now_utc: DateTime<Utc>) -> MarketSnapshot {
    let local_today = now_utc.with_timezone(&market.tz).date_naive();

    let mut sessions: Vec<UtcSession> = Vec::new();
    for offset in -LOOKBACK_DAYS..=LOOKAHEAD_DAYS {
        let date = local_today + Duration::days(offset);
        if !market.operates_on(date) {
            continue;
        }
        for seg in market.sessions {
            let Some(open) = resolve_local(market.tz, date, seg.open) else {
                continue;
            };
            let close_date = if seg.close <= seg.open {
                date + Duration::days(1)
            } else {
                date
            };
            let Some(close) = resolve_local(market.tz, close_date, seg.close) else {
                continue;
            };
            if close <= open {
                continue;
            }
            sessions.push(UtcSession {
                local_date: date,
                open,
                close,
            });
        }
    }
    sessions.sort_by_key(|s| s.open);

    let active = sessions
        .iter()
        .find(|s| s.open <= now_utc && now_utc < s.close);
    let closed_today = sessions
        .iter()
        .any(|s| s.local_date == local_today && s.close <= now_utc);
    let upcoming_today = sessions
        .iter()
        .any(|s| s.local_date == local_today && s.open > now_utc);
    let status = if active.is_some() {
        MarketStatus::Open
    } else if closed_today && upcoming_today {
        MarketStatus::Break
    } else {
        MarketStatus::Closed
    };

    let next_session = if active.is_none() {
        sessions
            .iter()
            .filter(|s| s.open > now_utc)
            .min_by_key(|s| s.open)
    } else {
        None
    };
    let next = if let Some(s) = active {
        Some(NextEvent {
            kind: NextKind::Close,
            at: s.close.with_timezone(&Madrid),
            wait: s.close - now_utc,
        })
    } else {
        next_session.map(|s| NextEvent {
            kind: if status == MarketStatus::Break && s.local_date == local_today {
                NextKind::Resume
            } else {
                NextKind::Open
            },
            at: s.open.with_timezone(&Madrid),
            wait: s.open - now_utc,
        })
    };

    let target_date = active
        .map(|s| s.local_date)
        .or_else(|| next_session.map(|s| s.local_date))
        .unwrap_or(local_today);

    let madrid_sessions = sessions
        .iter()
        .filter(|s| s.local_date == target_date)
        .map(|s| MadridSession {
            open: s.open.with_timezone(&Madrid),
            close: s.close.with_timezone(&Madrid),
        })
        .collect();
    let local_ranges = market
        .sessions
        .iter()
        .map(|seg| format!("{}–{}", fmt_hm_pair(seg.open), fmt_hm_pair(seg.close)))
        .collect::<Vec<_>>()
        .join(" · ");

    MarketSnapshot {
        status,
        target_date,
        target_is_today: target_date == local_today,
        madrid_sessions,
        local_ranges,
        next,
    }
}

fn fmt_hm_pair((hour, minute): (u32, u32)) -> String {
    format!("{hour:02}:{minute:02}")
}

fn weekday_short_es(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "lun",
        Weekday::Tue => "mar",
        Weekday::Wed => "mié",
        Weekday::Thu => "jue",
        Weekday::Fri => "vie",
        Weekday::Sat => "sáb",
        Weekday::Sun => "dom",
    }
}

fn weekday_long_es(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "lunes",
        Weekday::Tue => "martes",
        Weekday::Wed => "miércoles",
        Weekday::Thu => "jueves",
        Weekday::Fri => "viernes",
        Weekday::Sat => "sábado",
        Weekday::Sun => "domingo",
    }
}

const MONTHS_LONG_ES: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

/// Horario de la sesión en Madrid; si cruza la medianoche de Madrid se antepone
/// el día abreviado a cada extremo (p. ej. «jue 22:00 – vie 04:45»).
fn fmt_madrid_sessions(sessions: &[MadridSession]) -> String {
    if sessions.is_empty() {
        return "—".to_string();
    }
    sessions
        .iter()
        .map(|s| {
            let open_day = s.open.date_naive();
            let close_day = s.close.date_naive();
            let open = fmt_hm(s.open.time());
            let close = fmt_hm(s.close.time());
            if open_day == close_day {
                format!("{open}–{close}")
            } else {
                format!(
                    "{} {open} – {} {close}",
                    weekday_short_es(open_day.weekday()),
                    weekday_short_es(close_day.weekday())
                )
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn fmt_wait(wait: Duration) -> String {
    let secs = wait.num_seconds().max(0);
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        if hours > 0 {
            format!("{days} d {hours} h")
        } else {
            format!("{days} d")
        }
    } else if hours > 0 {
        if mins > 0 {
            format!("{hours} h {mins:02} min")
        } else {
            format!("{hours} h")
        }
    } else if mins > 0 {
        format!("{mins} min")
    } else {
        "menos de 1 min".to_string()
    }
}

fn fmt_event_when(at: DateTime<Tz>, madrid_today: NaiveDate) -> String {
    let day = at.date_naive();
    let day_label = if day == madrid_today {
        "hoy".to_string()
    } else if day == madrid_today + Duration::days(1) {
        "mañana".to_string()
    } else {
        format!("{} {}", weekday_short_es(day.weekday()), day.day())
    };
    format!("{day_label}, {} (Madrid)", fmt_hm(at.time()))
}

// ------------------------------------------------------------------- UI ----

fn card_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(16, 12))
}

fn status_dot(ui: &mut Ui, color: egui::Color32, radius: f32, height: f32) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(radius * 2.0 + 2.0, height), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), radius, color);
}

fn status_summary(ui: &mut Ui, color: egui::Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        status_dot(ui, color, 3.5, 16.0);
        ui.label(
            RichText::new(text)
                .strong()
                .size(13.0)
                .color(ui.visuals().text_color()),
        );
    });
}

fn market_row_ui(
    ui: &mut Ui,
    pal: &Palette,
    market: &Market,
    snap: &MarketSnapshot,
    madrid_today: NaiveDate,
) {
    let (status_label, status_color) = match snap.status {
        MarketStatus::Open => ("Abierto", pal.green),
        MarketStatus::Break => ("En pausa", pal.warn),
        MarketStatus::Closed => ("Cerrado", pal.muted),
    };
    let sub = if market.note.is_empty() {
        market.exchange.to_string()
    } else {
        format!("{} · {}", market.exchange, market.note)
    };
    let madrid_text = fmt_madrid_sessions(&snap.madrid_sessions);
    let local_day = if snap.target_is_today {
        "hoy".to_string()
    } else {
        format!(
            "{} {}",
            weekday_short_es(snap.target_date.weekday()),
            snap.target_date.day()
        )
    };
    let local_line = format!("Hora local ({local_day}): {}", snap.local_ranges);

    let (phrase, detail) = match &snap.next {
        Some(ev) => {
            let wait = fmt_wait(ev.wait);
            let (phrase, prefix) = match ev.kind {
                NextKind::Close => (format!("cierra en {wait}"), "Cierre"),
                NextKind::Resume => (format!("reanuda en {wait}"), "Reanudación"),
                NextKind::Open => (format!("abre en {wait}"), "Apertura"),
            };
            (
                phrase,
                format!("{prefix}: {}", fmt_event_when(ev.at, madrid_today)),
            )
        }
        None => ("sin próximos cambios".to_string(), String::new()),
    };

    ui.columns(3, |cols| {
        // Mercado
        let col = &mut cols[0];
        col.spacing_mut().item_spacing.y = 1.0;
        col.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            status_dot(ui, status_color, 4.0, 34.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(
                    egui::Label::new(
                        RichText::new(market.name)
                            .strong()
                            .size(14.5)
                            .color(pal.heading),
                    )
                    .wrap(),
                );
                ui.add(egui::Label::new(RichText::new(sub).size(11.5).color(pal.muted)).wrap());
            });
        });

        // Horario en Madrid
        let col = &mut cols[1];
        col.spacing_mut().item_spacing.y = 2.0;
        col.add(
            egui::Label::new(RichText::new(madrid_text).strong().size(14.5).color(pal.heading))
                .wrap(),
        );
        col.add(egui::Label::new(RichText::new(local_line).size(11.5).color(pal.muted)).wrap());

        // Estado y próximo cambio
        let col = &mut cols[2];
        col.spacing_mut().item_spacing.y = 2.0;
        col.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(
                RichText::new(status_label)
                    .strong()
                    .size(13.5)
                    .color(status_color),
            );
            ui.label(RichText::new("·").size(12.5).color(pal.subtle));
            ui.label(RichText::new(phrase).size(12.5).color(pal.text));
        });
        if !detail.is_empty() {
            col.add(egui::Label::new(RichText::new(detail).size(11.5).color(pal.muted)).wrap());
        }
    });
}

/// Muestra la pestaña de horarios completa, con la hora de Madrid en directo.
pub fn show(ui: &mut Ui, pal: &Palette) {
    // La hora y los contadores se refrescan una vez por segundo mientras la
    // pestaña está visible.
    ui.ctx().request_repaint_after(StdDuration::from_secs(1));

    let now = Utc::now();
    let madrid_now = now.with_timezone(&Madrid);
    let madrid_today = madrid_now.date_naive();
    let snapshots: Vec<MarketSnapshot> = MARKETS
        .iter()
        .map(|market| market_snapshot(market, now))
        .collect();
    let open_count = snapshots
        .iter()
        .filter(|s| s.status == MarketStatus::Open)
        .count();
    let break_count = snapshots
        .iter()
        .filter(|s| s.status == MarketStatus::Break)
        .count();
    let closed_count = MARKETS.len() - open_count - break_count;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);

            // Cabecera
            ui.label(
                RichText::new("Horarios · Mercados mundiales en hora de Madrid")
                    .strong()
                    .size(22.0)
                    .color(pal.heading),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Horas de apertura y cierre de la sesión regular de las principales bolsas del mundo convertidas automáticamente a hora de Madrid. Se aplican los cambios de horario de verano de cada país; no se incluyen festivos bursátiles ni subastas extraordinarias.",
                    )
                    .size(13.5)
                    .color(pal.muted),
                )
                .wrap(),
            );
            ui.add_space(10.0);

            // Tarjeta con reloj de Madrid y resumen de mercados abiertos.
            card_frame(pal).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(
                            RichText::new("HORA DE MADRID")
                                .strong()
                                .size(11.0)
                                .color(pal.subtle),
                        );
                        ui.label(
                            RichText::new(madrid_now.format("%H:%M:%S").to_string())
                                .strong()
                                .size(32.0)
                                .color(pal.heading),
                        );
                    });

                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "{}, {} de {} de {}",
                                weekday_long_es(madrid_now.weekday()),
                                madrid_now.day(),
                                MONTHS_LONG_ES
                                    [(madrid_now.month().clamp(1, 12) - 1) as usize],
                                madrid_now.year()
                            ))
                            .size(14.5)
                            .color(pal.text),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} · Europe/Madrid · horario de verano automático",
                                madrid_now.format("%Z (UTC%:z)")
                            ))
                            .size(12.0)
                            .color(pal.muted),
                        );
                    });

                    ui.add_space(12.0);
                    if ui.available_width() > 150.0 {
                        ui.separator();
                        ui.add_space(8.0);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(
                            RichText::new("AHORA MISMO")
                                .strong()
                                .size(11.0)
                                .color(pal.subtle),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            status_summary(ui, pal.green, &format!("{open_count} abiertos"));
                            status_summary(ui, pal.warn, &format!("{break_count} en pausa"));
                            status_summary(ui, pal.muted, &format!("{closed_count} cerrados"));
                        });
                        ui.label(
                            RichText::new(format!(
                                "{} mercados · las velas y las horas de cada fila son la sesión de hoy o la próxima sesión",
                                MARKETS.len()
                            ))
                            .size(11.5)
                            .color(pal.muted),
                        );
                    });
                });
            });
            ui.add_space(12.0);

            // Secciones por región
            for region in Region::ALL {
                let rows: Vec<(&Market, &MarketSnapshot)> = MARKETS
                    .iter()
                    .zip(snapshots.iter())
                    .filter(|(market, _)| market.region == region)
                    .collect();
                let region_open = rows
                    .iter()
                    .filter(|(_, snap)| snap.status == MarketStatus::Open)
                    .count();

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(region.label())
                            .strong()
                            .size(16.5)
                            .color(pal.heading),
                    );
                    ui.label(
                        RichText::new(format!("· {} de {} abiertos ahora", region_open, rows.len()))
                            .size(12.5)
                            .color(pal.muted),
                    );
                });
                ui.add_space(5.0);

                card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());

                    ui.columns(3, |cols| {
                        for (col, title) in cols.iter_mut().zip([
                            "MERCADO",
                            "HORARIO EN MADRID",
                            "ESTADO Y PRÓXIMO CAMBIO",
                        ]) {
                            col.label(
                                RichText::new(title)
                                    .strong()
                                    .size(11.0)
                                    .color(pal.subtle),
                            );
                        }
                    });
                    ui.add_space(4.0);
                    ui.separator();

                    for (index, (market, snap)) in rows.iter().enumerate() {
                        if index > 0 {
                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(6.0);
                        } else {
                            ui.add_space(8.0);
                        }
                        market_row_ui(ui, pal, market, snap, madrid_today);
                    }
                    ui.add_space(2.0);
                });
                ui.add_space(12.0);
            }

            ui.label(
                RichText::new(
                    "Los mercados que cruzan la medianoche de Madrid muestran el día abreviado junto a cada hora. Los días «Dom–Jue» corresponden a mercados de Oriente Medio y África que no operan en fin de semana occidental.",
                )
                .size(11.5)
                .color(pal.subtle),
            );
            ui.add_space(10.0);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market(name: &str) -> &'static Market {
        MARKETS
            .iter()
            .find(|m| m.name == name)
            .unwrap_or_else(|| panic!("mercado no encontrado: {name}"))
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn new_york_schedule_is_converted_to_madrid_with_dst() {
        // Invierno: NY EST (UTC-5) y Madrid CET (UTC+1) → 15:30–22:00.
        let winter = market_snapshot(market("Nueva York"), utc(2026, 1, 15, 14, 0));
        assert_eq!(winter.status, MarketStatus::Closed);
        assert_eq!(fmt_madrid_sessions(&winter.madrid_sessions), "15:30–22:00");
        let next = winter.next.as_ref().unwrap();
        assert_eq!(next.kind, NextKind::Open);
        assert_eq!(fmt_wait(next.wait), "30 min");

        // Semana en la que EE. UU. ya tiene horario de verano y la UE aún no:
        // NY EDT (UTC-4) frente a Madrid CET (UTC+1) → 14:30–21:00.
        let mismatch = market_snapshot(market("Nueva York"), utc(2026, 3, 20, 12, 0));
        assert_eq!(fmt_madrid_sessions(&mismatch.madrid_sessions), "14:30–21:00");

        // Verano: NY EDT y Madrid CEST (UTC+2) → de nuevo 15:30–22:00.
        let summer = market_snapshot(market("Nueva York"), utc(2026, 7, 15, 12, 0));
        assert_eq!(fmt_madrid_sessions(&summer.madrid_sessions), "15:30–22:00");
    }

    #[test]
    fn tokyo_lunch_break_is_detected_and_resumes_in_madrid_time() {
        // 12:00 en Tokio (JST) = 03:00 UTC, entre los dos tramos.
        let snap = market_snapshot(market("Tokio"), utc(2026, 1, 15, 3, 0));
        assert_eq!(snap.status, MarketStatus::Break);
        assert_eq!(
            fmt_madrid_sessions(&snap.madrid_sessions),
            "01:00–03:30 · 04:30–07:30"
        );
        let next = snap.next.as_ref().unwrap();
        assert_eq!(next.kind, NextKind::Resume);
        assert_eq!(fmt_wait(next.wait), "30 min");
        assert_eq!(fmt_hm(next.at.time()), "04:30");
    }

    #[test]
    fn weekend_shows_next_trading_session() {
        // Sábado 24 de enero de 2026.
        let snap = market_snapshot(market("Nueva York"), utc(2026, 1, 24, 12, 0));
        assert_eq!(snap.status, MarketStatus::Closed);
        assert_eq!(snap.target_date, NaiveDate::from_ymd_opt(2026, 1, 26).unwrap());
        assert!(!snap.target_is_today);
        assert_eq!(fmt_madrid_sessions(&snap.madrid_sessions), "15:30–22:00");
        let next = snap.next.as_ref().unwrap();
        assert_eq!(next.kind, NextKind::Open);
        assert_eq!(fmt_wait(next.wait), "2 d 2 h");
    }

    #[test]
    fn auckland_session_crosses_madrid_midnight() {
        // Jueves 15 de enero de 2026, 23:00 en Auckland: ya cerró; la próxima
        // sesión (viernes 16 local) empieza el jueves 22:00 en Madrid y acaba
        // el viernes 04:45 en Madrid.
        let snap = market_snapshot(market("Auckland"), utc(2026, 1, 15, 10, 0));
        assert_eq!(snap.target_date, NaiveDate::from_ymd_opt(2026, 1, 16).unwrap());
        assert_eq!(
            fmt_madrid_sessions(&snap.madrid_sessions),
            "jue 22:00 – vie 04:45"
        );
    }

    #[test]
    fn saudi_market_trades_sunday_to_thursday() {
        let saturday = market_snapshot(market("Riad"), utc(2026, 1, 17, 10, 0));
        assert_eq!(saturday.status, MarketStatus::Closed);
        assert_eq!(
            saturday.target_date,
            NaiveDate::from_ymd_opt(2026, 1, 18).unwrap()
        );
        let open = market_snapshot(market("Riad"), utc(2026, 1, 18, 8, 0));
        assert_eq!(open.status, MarketStatus::Open);
    }

    #[test]
    fn every_market_has_valid_sessions_and_a_snapshot() {
        let now = utc(2026, 1, 15, 12, 0);
        for m in MARKETS {
            assert!(!m.sessions.is_empty(), "{} sin tramos", m.name);
            let mut previous_close = None;
            for seg in m.sessions {
                assert!(seg.open < seg.close, "{}: tramo inválido", m.name);
                if let Some(prev) = previous_close {
                    assert!(prev <= seg.open, "{}: tramos solapados", m.name);
                }
                previous_close = Some(seg.close);
            }
            let snap = market_snapshot(m, now);
            assert!(
                !snap.madrid_sessions.is_empty(),
                "{} sin sesión objetivo",
                m.name
            );
            assert!(snap.next.is_some(), "{} sin próximo evento", m.name);
        }
    }

    #[test]
    fn wait_formatting_is_compact() {
        assert_eq!(fmt_wait(Duration::seconds(30)), "menos de 1 min");
        assert_eq!(fmt_wait(Duration::minutes(45)), "45 min");
        assert_eq!(fmt_wait(Duration::minutes(90)), "1 h 30 min");
        assert_eq!(fmt_wait(Duration::hours(5)), "5 h");
        assert_eq!(fmt_wait(Duration::hours(50)), "2 d 2 h");
    }
}
