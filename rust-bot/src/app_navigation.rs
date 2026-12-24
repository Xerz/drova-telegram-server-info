#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_descriptor_stays_within_telegram_limit_and_roundtrips_exact_station() {
        let cases = [
            Screen::Read("current", String::new()),
            Screen::Sessions {
                short: false,
                page: 0,
                station: None,
            },
            Screen::Sessions {
                short: true,
                page: 19,
                station: Some("synthetic-station1".into()),
            },
            Screen::Sessions {
                short: true,
                page: 19,
                station: Some("12345678-9abc-4def-8123-456789abcdef".into()),
            },
        ];
        for screen in cases {
            let body = refresh_body(u64::MAX, &screen).unwrap();
            assert_eq!(decode_refresh_body(&body), Some((u64::MAX, screen)));
            let mut payload = body.clone();
            payload.extend([0; REFRESH_TAG]);
            assert!(REFRESH_PREFIX.len() + URL_SAFE_NO_PAD.encode(payload).len() <= 64);
            assert!(decode_refresh_body(&body[..8]).is_none());
        }
        assert!(refresh_body(1, &Screen::Main).is_none());
        assert!(
            refresh_body(
                1,
                &Screen::Sessions {
                    short: false,
                    page: 100,
                    station: None,
                }
            )
            .is_none()
        );
        assert!(
            refresh_body(
                1,
                &Screen::Sessions {
                    short: false,
                    page: 0,
                    station: Some("not-a-canonical-uuid-identifier".into()),
                }
            )
            .is_none()
        );
    }

    #[test]
    fn read_only_refresh_survives_expired_frame_but_not_superseded_revision() {
        let screen = Screen::Sessions {
            short: true,
            page: 2,
            station: Some("alpha".into()),
        };
        let frame = Frame {
            owner: Some("test-owner".into()),
            revision: 42,
            created: Instant::now() - Duration::from_secs(3601),
            screens: vec![Screen::Main, screen.clone()],
            actions: vec![Action::Refresh, Action::Back],
        };
        assert!(frame.created.elapsed() > Duration::from_secs(3600));
        assert_eq!(
            refresh_screens(Some(&frame), "test-owner", 42, screen.clone(), false),
            Some(frame.screens.clone())
        );
        assert!(refresh_screens(Some(&frame), "test-owner", 41, screen.clone(), true).is_none());
        assert!(refresh_screens(Some(&frame), "other-owner", 42, screen.clone(), true).is_none());
        assert!(refresh_screens(None, "test-owner", 42, screen.clone(), false).is_none());
        assert_eq!(
            refresh_screens(None, "test-owner", 42, screen, true),
            Some(frame.screens)
        );
    }

    #[test]
    fn inline_budget_preserves_complete_unicode() {
        let source = format!("<pre>{}tail</pre>", "😀".repeat(3000));
        let (first, html, page, total) = inline_text(&source, 0);
        assert!(!html);
        assert_eq!((page, total), (0, 2));
        assert!(first.encode_utf16().count() <= 3900);
        assert!(first.starts_with("Текст 1/2"));
        assert!(!first.contains("tail"));
        let (last, _, page, _) = inline_text(&source, 3);
        assert_eq!(page, 1);
        assert!(last.ends_with("tail"));
        assert!(!last.contains("<pre>"));
    }

    #[test]
    fn only_mutation_callbacks_are_consumed() {
        for data in [
            "mg",
            "mp|p=2",
            "gs|g=one",
            "rd|s=one|e=1",
            "cr",
            "fcr",
            "up",
        ] {
            assert!(!consumes_action(data), "{data}");
        }
        for data in [
            "sa",
            "ss|s=one",
            "ms|s=one",
            "ry|d=1",
            "fm|c=off",
            "fcb",
            "fcc|d=xyz",
        ] {
            assert!(consumes_action(data), "{data}");
        }
    }

    #[test]
    fn picker_back_restores_screen_and_selection_preserves_filter() {
        let original = Screen::Sessions {
            short: true,
            page: 2,
            station: Some("first".into()),
        };
        let screens = vec![Screen::Main, original.clone(), Screen::Picker(0)];
        let (back, effect) = transition(&screens, &Action::Back).unwrap();
        assert_eq!(back.last(), Some(&original));
        assert_eq!(effect, None);
        let (picked, effect) =
            transition(&screens, &Action::Select(Some("second".into()))).unwrap();
        assert_eq!(
            picked.last(),
            Some(&Screen::Sessions {
                short: true,
                page: 0,
                station: Some("second".into()),
            })
        );
        assert_eq!(effect, Some(Some("second".into())));
        assert_eq!(picked.len(), 2);
    }

    #[test]
    fn refresh_and_pagination_do_not_push_history() {
        let screens = vec![
            Screen::Main,
            Screen::Sessions {
                short: false,
                page: 3,
                station: None,
            },
        ];
        assert_eq!(transition(&screens, &Action::Refresh).unwrap().0, screens);
        let (paged, _) = transition(&screens, &Action::Page(4)).unwrap();
        assert_eq!(paged.len(), screens.len());
        assert_eq!(
            transition(&paged, &Action::Back).unwrap().0,
            vec![Screen::Main]
        );
    }
}

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Screen {
    Main,
    Sessions {
        short: bool,
        page: usize,
        station: Option<String>,
    },
    Picker(usize),
    Read(&'static str, String),
    GameUpdates {
        search: String,
        page: usize,
        rendered: Option<(String, Vec<Vec<view::Button>>)>,
    },
    Management(String),
    Wizard {
        text: String,
        rows: Vec<Vec<view::Button>>,
    },
    Cached {
        text: String,
        rows: Vec<Vec<view::Button>>,
        station: Option<String>,
    },
}

#[derive(Clone)]
enum Action {
    Open(Screen),
    Refresh,
    Back,
    Page(usize),
    TextPage(usize),
    Toggle,
    Pick,
    Select(Option<String>),
    Legacy {
        data: String,
        replace: bool,
        station: Option<String>,
    },
    Inactive,
}

#[derive(Clone)]
pub(super) struct Frame {
    owner: Option<String>,
    revision: u64,
    created: Instant,
    screens: Vec<Screen>,
    actions: Vec<Action>,
}

// Telegram allows only 64 bytes of callback data. A signed, compact read-only
// descriptor fits even with a station UUID; ordinary actions still use the
// in-memory revision and cannot be recovered after expiry or restart.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::Mac;

// An older binary sees an invalid nv revision and leaves the message intact.
pub(super) const REFRESH_PREFIX: &str = "nv|r";
const REFRESH_TAG: usize = 16;
pub(super) const EXPIRED_MENU: &str = "Меню устарело. Откройте его заново командой.";

fn station_uuid(bytes: &[u8]) -> Option<String> {
    let bytes: &[u8; 16] = bytes.try_into().ok()?;
    let hex = format!("{:032x}", u128::from_be_bytes(*bytes));
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

fn refresh_body(revision: u64, screen: &Screen) -> Option<Vec<u8>> {
    let mut body = revision.to_be_bytes().to_vec();
    match screen {
        Screen::Read("current", _) => body.extend([0, 0]),
        Screen::Sessions {
            short,
            page,
            station,
        } => {
            if *page >= 100 {
                return None;
            }
            body.extend([if *short { 2 } else { 1 }, u8::try_from(*page).ok()?]);
            match station {
                None => body.push(0),
                Some(id) if !id.is_empty() && id.len() <= 18 => {
                    body.push(1);
                    body.extend(id.as_bytes());
                }
                Some(id) => {
                    let hex = id.replace('-', "");
                    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return None;
                    }
                    let raw = u128::from_str_radix(&hex, 16).ok()?.to_be_bytes();
                    // Preserve the exact identity, never canonicalize an opaque id.
                    if station_uuid(&raw).as_ref() != Some(id) {
                        return None;
                    }
                    body.push(2);
                    body.extend(raw);
                }
            }
        }
        _ => return None,
    }
    Some(body)
}

fn decode_refresh_body(body: &[u8]) -> Option<(u64, Screen)> {
    let revision = u64::from_be_bytes(body.get(..8)?.try_into().ok()?);
    let route = *body.get(8)?;
    let page = *body.get(9)? as usize;
    let screen = match (route, body.get(10..)?) {
        (0, []) if page == 0 => Screen::Read("current", String::new()),
        (1 | 2, station) if page < 100 => {
            let station = match station {
                [0] => None,
                [1, id @ ..] if !id.is_empty() && id.len() <= 18 => {
                    Some(std::str::from_utf8(id).ok()?.to_owned())
                }
                [2, id @ ..] => Some(station_uuid(id)?),
                _ => return None,
            };
            Screen::Sessions {
                short: route == 2,
                page,
                station,
            }
        }
        _ => return None,
    };
    Some((revision, screen))
}

fn refresh_code(
    telegram: &Telegram,
    chat: i64,
    owner: &str,
    revision: u64,
    screen: &Screen,
) -> Option<String> {
    let mut body = refresh_body(revision, screen)?;
    let tag = telegram
        .refresh_mac(chat, owner, &body)
        .finalize()
        .into_bytes();
    body.extend_from_slice(&tag[..REFRESH_TAG]);
    let code = format!("{REFRESH_PREFIX}{}", URL_SAFE_NO_PAD.encode(body));
    (code.len() <= 64).then_some(code)
}

fn verified_refresh(
    telegram: &Telegram,
    chat: i64,
    owner: &str,
    data: &str,
) -> Option<(u64, Screen)> {
    if data.len() > 64 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(data.strip_prefix(REFRESH_PREFIX)?)
        .ok()?;
    let (body, tag) = bytes.split_at_checked(bytes.len().checked_sub(REFRESH_TAG)?)?;
    telegram
        .refresh_mac(chat, owner, body)
        .verify_truncated_left(tag)
        .ok()?;
    decode_refresh_body(body)
}

// For a lost frame, require the Telegram-supplied message's own current
// keyboard. CallbackQuery.data itself is untrusted and may be transplanted.
fn message_has_refresh(message: &Value, bot_id: Option<i64>, data: &str) -> bool {
    bot_id.is_some()
        && message["from"]["id"].as_i64() == bot_id
        && message["reply_markup"]["inline_keyboard"]
            .as_array()
            .is_some_and(|rows| {
                rows.iter()
                    .filter_map(Value::as_array)
                    .flatten()
                    .any(|b| b["text"] == "Обновить" && b["callback_data"].as_str() == Some(data))
            })
}

fn refresh_screens(
    frame: Option<&Frame>,
    owner: &str,
    revision: u64,
    screen: Screen,
    has_keyboard: bool,
) -> Option<Vec<Screen>> {
    if let Some(frame) = frame {
        // Even expired frames must reject a superseded revision. Refresh
        // has no state writes; don't impose the mutation lifetime on it.
        if frame.revision != revision
            || frame.owner.as_deref() != Some(owner)
            || !frame.actions.iter().any(|a| matches!(a, Action::Refresh))
            || frame.screens.last() != Some(&screen)
        {
            return None;
        }
        Some(frame.screens.clone())
    } else {
        has_keyboard.then(|| vec![Screen::Main, screen])
    }
}

type Selection = Option<Option<String>>;
type Layout = Vec<Vec<(String, Action)>>;

fn inline_text(text: &str, requested: usize) -> (String, bool, usize, usize) {
    if text.encode_utf16().count() <= 3900 {
        return (text.into(), true, 0, 1);
    }
    let plain = crate::telegram::plain_text(text);
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut units = 0;
    for c in plain.chars() {
        let n = c.len_utf16();
        if units + n > 3800 {
            parts.push(std::mem::take(&mut current));
            units = 0;
        }
        units += n;
        current.push(c);
    }
    if !current.is_empty() || parts.is_empty() {
        parts.push(current);
    }
    let total = parts.len();
    let index = requested.min(total - 1);
    let text = if total > 1 {
        format!("Текст {}/{}\n\n{}", index + 1, total, parts[index])
    } else {
        parts.pop().unwrap()
    };
    (text, false, index, total)
}

// Dashboard rows have self-contained HTML. Page by complete rows so emphasis
// survives navigation; use the existing safe plain-text fallback for a giant row.
fn current_inline_text(text: &str, requested: usize) -> (String, bool, usize, usize) {
    if text.encode_utf16().count() <= 3900 {
        return inline_text(text, requested);
    }
    let mut pages = Vec::new();
    let mut page = String::new();
    let mut units = 0;
    for line in text.split('\n') {
        let n = line.encode_utf16().count();
        if n > 3800 {
            return inline_text(text, requested);
        }
        if units + 1 + n > 3800 {
            pages.push(std::mem::take(&mut page));
            units = 0;
        }
        if !page.is_empty() {
            page.push('\n');
            units += 1;
        }
        page.push_str(line);
        units += n;
    }
    if !page.is_empty() {
        pages.push(page);
    }
    let total = pages.len();
    let index = requested.min(total - 1);
    (
        format!("Текст {}/{}\n\n{}", index + 1, total, pages[index]),
        true,
        index,
        total,
    )
}

fn consumes_action(data: &str) -> bool {
    matches!(
        data.split('|').next().unwrap_or_default(),
        "sa" | "ss"
            | "ms"
            | "mn"
            | "fm"
            | "fcm"
            | "fcd"
            | "fcb"
            | "fcc"
            | "fcx"
            | "um"
            | "ua"
            | "ur"
            | "ub"
            | "ry"
            | "rn"
    )
}

// The renderer's refresh callback identifies the actual page after clamping or
// a bulk action. Do not retain the old page just because the action started there.
fn game_panel_page(view: &View) -> Option<usize> {
    view.rows.iter().flatten().find_map(|(label, data)| {
        if label == "Обновить" {
            data.strip_prefix("up|p=")?.parse().ok()
        } else {
            None
        }
    })
}

// Only successful settings panels have the corresponding explicit controls.
// Error replies must stay visible and must not be reinterpreted as a successful read.
fn feedback_read(cmd: &str, view: &View) -> Option<Screen> {
    let (route, controls): (&str, &[&str]) = match cmd {
        "feedback_notifications" | "feedback_personal_mode" | "fm" => {
            ("feedback_notifications", &["fm", "fc"])
        }
        "feedback_channel"
        | "feedback_channel_mode"
        | "feedback_disconnect"
        | "fc"
        | "fcr"
        | "fcm"
        | "fcd" => ("feedback_channel", &["fcm", "fcd", "fcb"]),
        _ => return None,
    };
    view.rows
        .iter()
        .flatten()
        .any(|(_, data)| {
            data.split('|')
                .next()
                .is_some_and(|act| controls.contains(&act))
        })
        .then(|| Screen::Read(route, String::new()))
}

fn transition(screens: &[Screen], action: &Action) -> Option<(Vec<Screen>, Selection)> {
    let mut next = screens.to_vec();
    let mut selection = None;
    match action {
        Action::Open(screen) => next.push(screen.clone()),
        Action::Refresh => {}
        Action::Legacy { .. } | Action::TextPage(_) | Action::Inactive => return None,
        Action::Back => {
            if next.len() < 2 {
                return None;
            }
            next.pop();
        }
        Action::Page(target) => match next.last_mut()? {
            Screen::Sessions { page, .. } | Screen::Picker(page) => *page = *target,
            _ => return None,
        },
        Action::Toggle => match next.last_mut()? {
            Screen::Sessions { short, page, .. } => {
                *short = !*short;
                *page = 0;
            }
            _ => return None,
        },
        Action::Pick if matches!(next.last(), Some(Screen::Sessions { .. })) => {
            next.push(Screen::Picker(0))
        }
        Action::Pick => return None,
        Action::Select(station) => {
            if matches!(next.last(), Some(Screen::Picker(_))) {
                next.pop();
            }
            match next.last_mut()? {
                Screen::Sessions {
                    station: selected,
                    page,
                    ..
                } => {
                    *selected = station.clone();
                    *page = 0;
                    selection = Some(station.clone());
                }
                _ => return None,
            }
        }
    }
    Some((next, selection))
}

impl App {
    pub(super) fn navigation_entry(cmd: &str, args: &str) -> bool {
        matches!(
            cmd,
            "start"
                | "sessions"
                | "sessions_short"
                | "current"
                | "stations"
                | "stationsInfo"
                | "account_menu"
                | "account"
                | "usage"
                | "promocodes"
                | "promocode"
                | "station_manage"
                | "manage"
                | "games"
                | "game"
                | "game_hide"
                | "game_show"
                | "game_hide_all"
                | "publish_choice"
                | "desktop_choice"
                | "updates_choice"
                | "game_mode"
                | "game_add"
                | "game_remove"
                | "feedback_personal_mode"
                | "feedback_channel_mode"
                | "feedback_disconnect"
                | "disabled"
                | "server_source"
                | "server_description"
                | "desktop_on"
                | "desktop_off"
                | "updates_on"
                | "updates_off"
                | "game_updates"
                | "feedback_notifications"
                | "feedback_channel"
                | "help"
        ) || (cmd == "station" && args != "all")
    }

    pub(super) async fn open_navigation(&mut self, chat: i64, cmd: &str, args: &str) -> Result<()> {
        let profile = self.store.profile(chat)?;
        let mut screens = vec![Screen::Main];
        let read = |cmd, args: &str| Screen::Read(cmd, args.to_owned());
        match cmd {
            "start" => (),
            "sessions" | "sessions_short" => screens.push(Screen::Sessions {
                short: cmd == "sessions_short" || args == "short",
                page: 0,
                station: profile.station.clone(),
            }),
            "station" => screens.push(read("station", args)),
            "current" => screens.push(read("current", "")),
            "station_manage" => screens.extend([read("current", ""), read("station_manage", args)]),
            "manage" => {
                screens.extend([read("current", ""), read("station_manage", "")]);
                screens.push(self.preview_screen(chat, "manage", args).await?);
            }
            "account_menu" => screens.push(read("account_menu", args)),
            "account" | "usage" | "promocodes" | "promocode" => {
                screens.push(read("account_menu", ""));
                let name = match cmd {
                    "account" => "account",
                    "usage" => "usage",
                    "promocodes" => "promocodes",
                    _ => "promocode",
                };
                if name == "promocode" {
                    screens.push(self.preview_screen(chat, name, args).await?);
                } else {
                    screens.push(read(name, args));
                }
            }
            "games" | "game" | "game_hide" | "game_show" | "game_hide_all" | "server_source"
            | "server_description" | "desktop_on" | "desktop_off" | "updates_on"
            | "updates_off" | "publish_choice" | "desktop_choice" | "updates_choice" => {
                screens.extend([read("current", ""), read("station_manage", "")]);
                if let Some(station) = &profile.station {
                    screens.push(Screen::Management(station.clone()));
                }
                let name = match cmd {
                    "games" => "games",
                    "game" => "game",
                    "game_hide" => "game_hide",
                    "game_show" => "game_show",
                    "game_hide_all" => "game_hide_all",
                    "publish_choice" => "publish_choice",
                    "desktop_choice" => "desktop_choice",
                    "updates_choice" => "updates_choice",
                    "server_source" => "server_source",
                    "server_description" => "server_description",
                    "desktop_on" => "desktop_on",
                    "desktop_off" => "desktop_off",
                    "updates_on" => "updates_on",
                    _ => "updates_off",
                };
                if matches!(name, "game" | "game_hide" | "game_show" | "game_hide_all") {
                    screens.push(read("games", ""));
                }
                if matches!(name, "game_hide" | "game_show" | "game_hide_all") && !args.is_empty() {
                    screens.push(read("game", args));
                }
                if matches!(name, "game" | "games" | "server_source") {
                    screens.push(read(name, args));
                } else {
                    screens.push(self.preview_screen(chat, name, args).await?);
                }
            }
            "stations" | "stationsInfo" => screens.push(read("stations", args)),
            "disabled" => screens.push(read("disabled", args)),
            "help" => screens.push(read("help", args)),
            "game_updates" => screens.push(Screen::GameUpdates {
                search: args.chars().take(100).collect(),
                page: 0,
                rendered: None,
            }),
            "feedback_notifications" => screens.push(read("feedback_notifications", "")),
            "game_mode" | "game_add" | "game_remove" => {
                screens.push(self.preview_screen(chat, cmd, args).await?);
            }
            "feedback_personal_mode" | "feedback_channel_mode" | "feedback_disconnect" => {
                screens.push(self.preview_screen(chat, cmd, args).await?);
            }
            "feedback_channel" => {
                screens.push(read("feedback_notifications", ""));
                if args.is_empty() {
                    screens.push(read("feedback_channel", ""));
                } else {
                    // The explicit numeric command may write once; revisiting it
                    // via Back only restores a safe screen, never the command.
                    screens.push(self.preview_screen(chat, "feedback_channel", args).await?);
                }
            }
            _ => return Ok(()),
        }
        let result = self
            .render_navigation(chat, None, profile.owner, screens, None)
            .await;
        if result.is_err() && cmd == "manage" && self.telegram.effects.check().is_ok() {
            self.store.select(chat, profile.station.as_deref())?;
        }
        result
    }

    async fn preview_screen(&mut self, chat: i64, cmd: &str, args: &str) -> Result<Screen> {
        let view = match self.handle(chat, cmd, args, 0).await {
            Ok(Out::Text(view)) => view,
            Ok(_) => return Err(anyhow::anyhow!("expected inline preview")),
            Err(error) => Self::navigation_error(&error).into(),
        };
        if let Some(screen) = feedback_read(cmd, &view) {
            return Ok(screen);
        }
        Ok(Screen::Cached {
            text: view.text,
            rows: view.rows,
            station: self.store.profile(chat)?.station,
        })
    }

    pub(super) fn navigation_error(err: &anyhow::Error) -> &'static str {
        if needs_token(err) {
            UNAUTHORIZED
        } else {
            view::UNAVAILABLE
        }
    }

    pub(super) fn expired_navigation(&self, chat: i64, message: Option<i64>) -> bool {
        message
            .and_then(|id| self.nav.get(&(chat, id)))
            .is_none_or(|frame| frame.created.elapsed() >= Duration::from_secs(3600))
    }

    pub(super) async fn refresh_navigation_callback(
        &mut self,
        chat: i64,
        message: &Value,
        callback: &Value,
        data: &str,
    ) -> Result<()> {
        let profile = self.store.profile(chat)?;
        let target = (|| {
            let msg = message["message_id"].as_i64().filter(|id| *id > 0)?;
            let owner = profile.owner.as_deref()?;
            profile.token.as_ref()?;
            let (revision, screen) = verified_refresh(&self.telegram, chat, owner, data)?;
            let frame = self.nav.get(&(chat, msg));
            let screens = refresh_screens(
                frame,
                owner,
                revision,
                screen,
                frame.is_none() && message_has_refresh(message, self.bot_id, data),
            )?;
            Some((msg, screens))
        })();
        if let Some(cid) = callback["id"].as_str() {
            let mut answer = json!({"callback_query_id":cid});
            if target.is_none() {
                answer["text"] = EXPIRED_MENU.into();
            }
            let _ = self.telegram.call("answerCallbackQuery", &answer).await;
        }
        let Some((msg, screens)) = target else {
            return Ok(());
        };
        self.render_navigation(chat, Some(msg), profile.owner, screens, None)
            .await
    }

    pub(super) async fn navigation_callback(
        &mut self,
        chat: i64,
        msg: Option<i64>,
        data: &str,
    ) -> Result<()> {
        let Some(msg) = msg else {
            return Ok(());
        };
        let mut fields = data.split('|');
        let (Some("nv"), Some(revision), Some(index), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Ok(());
        };
        let (Ok(revision), Ok(index)) = (revision.parse::<u64>(), index.parse::<usize>()) else {
            return Ok(());
        };
        let Some(frame) = self
            .nav
            .get(&(chat, msg))
            .filter(|frame| {
                frame.revision == revision && frame.created.elapsed() < Duration::from_secs(3600)
            })
            .cloned()
        else {
            return Ok(());
        };
        let profile = self.store.profile(chat)?;
        if profile.owner != frame.owner {
            return Ok(());
        }
        let Some(action) = frame.actions.get(index) else {
            return Ok(());
        };
        if let Action::Legacy {
            data,
            replace,
            station,
        } = action
        {
            if Self::station_bound(data) && &profile.station != station {
                return Ok(());
            }
            // A previous wizard may still have buttons when another message
            // owns the draft. Only the live wizard may restart the picker.
            if data == "fcb"
                && matches!(frame.screens.last(), Some(Screen::Wizard { .. }))
                && !self
                    .valid_channel_draft(chat)?
                    .is_some_and(|draft| draft.navigation_message == Some(msg))
            {
                return Ok(());
            }
            // Consume the exact action before invoking the legacy handler. Back
            // renders the parent without repeating a mutation or a confirmation.
            if consumes_action(data)
                && let Some(active) = self.nav.get_mut(&(chat, msg))
            {
                active.actions[index] = Action::Inactive;
            }
            if data == "fcb" {
                return self.open_channel_navigation(chat, msg, frame).await;
            }
            let game_search = match frame.screens.last() {
                Some(Screen::GameUpdates { search, .. }) => Some(search.as_str()),
                _ => None,
            };
            let reply = self.handle_callback(chat, data, true, game_search).await;
            let Out::Text(view) = (match reply {
                Ok(value) => value,
                Err(err) if needs_token(&err) => Out::Text(UNAUTHORIZED.into()),
                // On an unavailable read preserve the previous revision and allow retry.
                Err(_) if !consumes_action(data) => return Ok(()),
                Err(err) => return Err(err),
            }) else {
                return Ok(());
            };
            let mut screens = frame.screens;
            if let Some(Screen::GameUpdates { page, rendered, .. }) = screens.last_mut() {
                *page = game_panel_page(&view).unwrap_or(*page);
                *rendered = Some((view.text, view.rows));
                return self
                    .render_navigation(chat, Some(msg), frame.owner, screens, None)
                    .await;
            }
            let act = data.split('|').next().unwrap_or_default();
            if matches!(screens.last(), Some(Screen::Wizard { .. }))
                && !self.channel_drafts.contains_key(&chat)
            {
                screens.pop();
                // Confirm/cancel returns the personal panel from the legacy handler.
                // Return to the live channel parent only on success. A stale/denied
                // reply must remain visible, even if its wizard has disappeared.
                if feedback_read("feedback_notifications", &view).is_some() {
                    return self
                        .render_navigation(chat, Some(msg), frame.owner, screens, None)
                        .await;
                }
            }
            if let Some(screen) = feedback_read(act, &view) {
                if *replace {
                    screens.pop();
                }
                screens.push(screen);
                return self
                    .render_navigation(chat, Some(msg), frame.owner, screens, None)
                    .await;
            }
            // A rejected feedback mutation shows its reply over the live panel.
            // Back then reloads it without executing the rejected action again.
            if *replace && !matches!(act, "fm" | "fcm" | "fcd") {
                screens.pop();
            }
            screens.push(Screen::Cached {
                text: view.text,
                rows: view.rows,
                station: self.store.profile(chat)?.station,
            });
            let result = self
                .render_navigation(chat, Some(msg), frame.owner, screens, None)
                .await;
            if result.is_err() && matches!(data.split('|').next(), Some("ss" | "sa" | "ms" | "mn"))
            {
                self.store.select(chat, profile.station.as_deref())?;
                if let Some(active) = self.nav.get_mut(&(chat, msg)) {
                    active.actions[index] = action.clone();
                }
            }
            return result;
        }
        if let Action::TextPage(page) = action {
            return self
                .render_navigation_at(chat, Some(msg), frame.owner, frame.screens, None, *page)
                .await;
        }
        let Some((screens, selection)) = transition(&frame.screens, action) else {
            return Ok(());
        };
        if matches!(action, Action::Back) {
            if matches!(frame.screens.last(), Some(Screen::Wizard { .. }))
                && self
                    .channel_drafts
                    .get(&chat)
                    .is_some_and(|draft| draft.navigation_message == Some(msg))
            {
                self.channel_drafts.remove(&chat);
                let _ = self.clear_channel_picker(chat).await;
            }
            if let Some(Screen::Cached { rows, .. }) = frame.screens.last() {
                for (_, data) in rows.iter().flatten() {
                    if let Some(seq) = data
                        .strip_prefix("ry|d=")
                        .and_then(|id| id.parse::<u64>().ok())
                    {
                        self.pending.remove(&seq);
                    }
                }
            }
        }
        self.render_navigation(chat, Some(msg), frame.owner, screens, selection)
            .await
    }

    async fn open_channel_navigation(
        &mut self,
        chat: i64,
        message: i64,
        frame: Frame,
    ) -> Result<()> {
        let reply = self.begin_channel(chat).await?;
        let mut screens = frame.screens;
        if matches!(screens.last(), Some(Screen::Wizard { .. })) {
            screens.pop();
        }
        if let Out::Text(view) = reply {
            screens.push(Screen::Cached {
                text: view.text,
                rows: view.rows,
                station: self.store.profile(chat)?.station,
            });
        } else {
            if let Some(draft) = self.channel_drafts.get_mut(&chat) {
                draft.navigation_message = Some(message);
            }
            screens.push(Screen::Wizard {
                text: "Подключение канала отзывов\nВыберите канал на клавиатуре или перешлите сообщение из него.".into(),
                rows: vec![],
            });
        }
        let result = self
            .render_navigation(chat, Some(message), frame.owner, screens, None)
            .await;
        if result.is_err()
            && self
                .channel_drafts
                .get(&chat)
                .is_some_and(|draft| draft.navigation_message == Some(message))
        {
            self.channel_drafts.remove(&chat);
            let _ = self.clear_channel_picker(chat).await;
        }
        result
    }

    pub(super) async fn channel_navigation_input(
        &mut self,
        chat: i64,
        message: i64,
        reply: Out,
    ) -> Result<()> {
        let Some(frame) = self.nav.get(&(chat, message)).cloned() else {
            return Ok(());
        };
        let mut screens = frame.screens;
        if !matches!(screens.last(), Some(Screen::Wizard { .. })) {
            return Ok(());
        }
        screens.pop();
        if self.channel_drafts.contains_key(&chat)
            && let Out::Text(view) = reply
        {
            screens.push(Screen::Wizard {
                text: view.text,
                rows: view.rows,
            });
        }
        self.render_navigation(chat, Some(message), frame.owner, screens, None)
            .await
    }

    async fn render_navigation(
        &mut self,
        chat: i64,
        message: Option<i64>,
        owner_at_open: Option<String>,
        screens: Vec<Screen>,
        selection: Selection,
    ) -> Result<()> {
        self.render_navigation_at(chat, message, owner_at_open, screens, selection, 0)
            .await
    }

    async fn render_navigation_at(
        &mut self,
        chat: i64,
        message: Option<i64>,
        owner_at_open: Option<String>,
        mut screens: Vec<Screen>,
        selection: Selection,
        text_page: usize,
    ) -> Result<()> {
        let profile = self.store.profile(chat)?;
        if profile.owner != owner_at_open {
            return Ok(());
        }
        let screen = screens.last_mut().context("missing navigation screen")?;
        let rendered = self.navigation_view(chat, screen, &profile).await;
        let (mut output, layout) = match rendered {
            Ok(view) => view,
            Err(err) if needs_token(&err) => (UNAUTHORIZED.into(), vec![]),
            Err(_) if message.is_some() => return Ok(()),
            Err(err) => (
                View::from(Self::navigation_error(&err)),
                vec![vec![("Обновить".into(), Action::Refresh)]],
            ),
        };
        let mut layout = layout;
        let (text, html, index, count) =
            if matches!(screen, Screen::Read("current" | "promocodes", _)) {
                current_inline_text(&output.text, text_page)
            } else {
                inline_text(&output.text, text_page)
            };
        let mut text_nav = vec![];
        if index > 0 {
            text_nav.push(("← Текст".into(), Action::TextPage(index - 1)));
        }
        if index + 1 < count {
            text_nav.push(("Текст →".into(), Action::TextPage(index + 1)));
        }
        if !text_nav.is_empty() {
            layout.push(text_nav);
        }
        if screens.len() > 1 {
            layout.push(vec![("Назад".into(), Action::Back)]);
        }
        self.counter = self.counter.wrapping_add(1);
        let revision = self.counter;
        let durable = owner_at_open
            .as_deref()
            .and_then(|owner| refresh_code(&self.telegram, chat, owner, revision, screens.last()?));
        let mut actions = Vec::new();
        output.rows = layout
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|(label, action)| {
                        let code = if matches!(action, Action::Refresh) {
                            durable
                                .clone()
                                .unwrap_or_else(|| format!("nv|{revision}|{}", actions.len()))
                        } else {
                            format!("nv|{revision}|{}", actions.len())
                        };
                        if let Action::Legacy { data, .. } = &action
                            && let Some(seq) = data
                                .strip_prefix("ry|d=")
                                .and_then(|id| id.parse::<u64>().ok())
                            && let Some(pending) = self.pending.get_mut(&seq)
                        {
                            pending.scoped = true;
                        }
                        actions.push(action);
                        button(label, code)
                    })
                    .collect()
            })
            .collect();

        // A navigated screen must stay in the same message: never fall back to sendMessage
        // after an edit failure. Install the new revision only after an acknowledged edit.
        let mut payload = json!({"chat_id":chat,"text":text,
            "reply_markup":output.keyboard(),"link_preview_options":{"is_disabled":true}});
        if html {
            payload["parse_mode"] = "HTML".into();
        }
        let result = if let Some(message) = message {
            payload["message_id"] = message.into();
            self.telegram.call("editMessageText", &payload).await?
        } else {
            self.telegram.call("sendMessage", &payload).await?
        };
        if let Some(selected) = selection {
            if profile.token.is_some() && profile.owner.is_some() {
                self.store.select(chat, selected.as_deref())?;
            }
        }
        if let Some(msg) = message.or_else(|| result["message_id"].as_i64()) {
            self.nav
                .retain(|_, frame| frame.created.elapsed() < Duration::from_secs(3600));
            if self.nav.len() >= 4096
                && let Some(key) = self
                    .nav
                    .iter()
                    .min_by_key(|(_, f)| f.created)
                    .map(|(key, _)| *key)
            {
                self.nav.remove(&key);
            }
            self.nav.insert(
                (chat, msg),
                Frame {
                    owner: owner_at_open,
                    revision,
                    created: Instant::now(),
                    screens,
                    actions,
                },
            );
        }
        Ok(())
    }

    async fn navigation_view(
        &mut self,
        chat: i64,
        screen: &mut Screen,
        profile: &Profile,
    ) -> Result<(View, Layout)> {
        if let Screen::GameUpdates {
            search,
            page,
            rendered,
        } = screen
        {
            let view = if let Some((text, rows)) = rendered.take() {
                View { text, rows }
            } else {
                self.game_notice_command(chat, "game_updates", "", search, *page)
                    .await?
            };
            *page = game_panel_page(&view).unwrap_or(*page);
            let layout = Self::legacy_layout(&view.rows, &profile.station);
            return Ok((view, layout));
        }
        if let Screen::Read(cmd, args) = screen {
            let Out::Text(view) = self.handle(chat, cmd, args, 0).await? else {
                return Ok((View::default(), vec![]));
            };
            let mut rows = Self::legacy_layout(&view.rows, &profile.station);
            if *cmd == "current" {
                for (_, action) in rows.iter_mut().flatten() {
                    if matches!(action, Action::Legacy { data, .. } if data == "cr") {
                        *action = Action::Refresh;
                    }
                }
            }
            if *cmd == "account_menu" {
                rows = vec![
                    vec![(
                        "Баланс и выплаты".into(),
                        Action::Open(Screen::Read("account", String::new())),
                    )],
                    vec![(
                        "Статистика использования".into(),
                        Action::Open(Screen::Read("usage", String::new())),
                    )],
                    vec![(
                        "Неактивированные промокоды".into(),
                        Action::Open(Screen::Read("promocodes", String::new())),
                    )],
                    vec![(
                        "Обновления игр".into(),
                        Action::Open(Screen::GameUpdates {
                            search: String::new(),
                            page: 0,
                            rendered: None,
                        }),
                    )],
                ];
            }
            return Ok((view, rows));
        }
        if let Screen::Wizard { text, rows } = screen {
            return Ok((
                View::from(text.clone()),
                Self::legacy_layout(rows, &profile.station),
            ));
        }
        if let Screen::Cached {
            text,
            rows,
            station,
        } = screen
        {
            return Ok((View::from(text.clone()), Self::legacy_layout(rows, station)));
        }
        let (Some(token), Some(owner)) = (profile.token.as_deref(), profile.owner.as_deref())
        else {
            return Ok((
                View::from(if matches!(screen, Screen::Main) {
                    view::START
                } else {
                    view::NOT_CONNECTED
                }),
                vec![],
            ));
        };
        let catalog = &self.catalog;
        let mut client = self.drova(token).bind(&self.store, chat, profile)?;
        async {
            let stations = client.stations(owner).await?;
            match screen {
                Screen::Main => Ok((
                    view::start(&stations, profile.station.as_deref(), profile.limit),
                    vec![
                        vec![(
                            "Последние сессии".into(),
                            Action::Open(Screen::Sessions {
                                short: false,
                                page: 0,
                                station: profile.station.clone(),
                            }),
                        )],
                        vec![(
                            "Текущее состояние станций".into(),
                            Action::Open(Screen::Read("current", String::new())),
                        )],
                        vec![(
                            "Меню аккаунта".into(),
                            Action::Open(Screen::Read("account_menu", String::new())),
                        )],
                        vec![(
                            "Обновления игр".into(),
                            Action::Open(Screen::GameUpdates {
                                search: String::new(),
                                page: 0,
                                rendered: None,
                            }),
                        )],
                        vec![(
                            "Уведомления об отзывах".into(),
                            Action::Open(Screen::Read("feedback_notifications", String::new())),
                        )],
                    ],
                )),
                Screen::Picker(page) => {
                    *page = (*page).min(stations.len().saturating_sub(1) / 8);
                    let mut rows = vec![vec![("Все станции".into(), Action::Select(None))]];
                    for station in stations.iter().skip(8 * *page).take(8) {
                        rows.push(vec![(
                            view::station_display_name(station),
                            Action::Select(Some(station.uuid.clone())),
                        )]);
                    }
                    let mut pages = Vec::new();
                    if *page > 0 {
                        pages.push(("← Страница".into(), Action::Page(*page - 1)));
                    }
                    if (*page + 1) * 8 < stations.len() {
                        pages.push(("Страница →".into(), Action::Page(*page + 1)));
                    }
                    if !pages.is_empty() {
                        rows.push(pages);
                    }
                    Ok((View::from("Выберите станцию:"), rows))
                }
                Screen::Sessions {
                    short,
                    page,
                    station,
                } => {
                    anyhow::ensure!(
                        station
                            .as_deref()
                            .is_none_or(|id| stations.iter().any(|s| s.uuid == id)),
                        "selected station unavailable"
                    );
                    let mut rows = client
                        .session_page(owner, station.as_deref(), profile.limit)
                        .await?;
                    rows.retain(|r| {
                        r.merchant_id.as_deref().is_none_or(|id| id == owner)
                            && stations.iter().any(|known| known.uuid == r.server_id)
                            && station.as_deref().is_none_or(|id| id == r.server_id)
                    });
                    rows.truncate(profile.limit as usize);
                    let timezone = profile
                        .timezone
                        .as_deref()
                        .and_then(|tz| tz.parse().ok())
                        .unwrap_or_else(view::timezone);
                    let catalog = if catalog.is_empty() {
                        Self::products(&mut client).await.unwrap_or_default()
                    } else {
                        catalog.clone()
                    };
                    *page = view::session_page(
                        &rows,
                        *page,
                        *short,
                        chrono::Utc::now().timestamp_millis(),
                    );
                    let view = view::lines_for_sessions(
                        &rows,
                        &stations,
                        &catalog,
                        profile.limit,
                        station.as_deref(),
                        *page,
                        *short,
                        timezone,
                    );
                    let mut layout = vec![
                        vec![
                            ("Обновить".into(), Action::Refresh),
                            (
                                if *short {
                                    "Показать все"
                                } else {
                                    "Скрыть короткие"
                                }
                                .into(),
                                Action::Toggle,
                            ),
                        ],
                        vec![
                            ("Все станции".into(), Action::Select(None)),
                            ("Выбрать станцию".into(), Action::Pick),
                        ],
                    ];
                    let mut pages = Vec::new();
                    if *page > 0 {
                        pages.push(("← Страница".into(), Action::Page(*page - 1)));
                    }
                    if view::session_page(
                        &rows,
                        *page + 1,
                        *short,
                        chrono::Utc::now().timestamp_millis(),
                    ) > *page
                    {
                        pages.push(("Страница →".into(), Action::Page(*page + 1)));
                    }
                    if !pages.is_empty() {
                        layout.push(pages);
                    }
                    Ok((view, layout))
                }
                Screen::Management(id) => {
                    let st = stations
                        .iter()
                        .find(|st| &st.uuid == id)
                        .context("selected station unavailable")?;
                    let timezone = profile
                        .timezone
                        .as_deref()
                        .and_then(|tz| tz.parse().ok())
                        .unwrap_or_else(view::timezone);
                    let view = self.management(st, &mut client, owner, timezone).await?;
                    let layout = Self::legacy_layout(&view.rows, &Some(id.clone()));
                    Ok((view, layout))
                }
                Screen::Read(..)
                | Screen::GameUpdates { .. }
                | Screen::Cached { .. }
                | Screen::Wizard { .. } => unreachable!(),
            }
        }
        .await
        .context("could not load navigation view")
    }
    fn station_bound(data: &str) -> bool {
        // Confirm only on the original station. Cancellation (rn) must still
        // discard this chat's pending request after a different station is selected.
        matches!(
            data.split('|').next().unwrap_or_default(),
            "mg" | "mx" | "gp" | "gs" | "gh" | "gw" | "gt" | "ga" | "rp" | "rd" | "ru" | "ry"
        )
    }

    fn legacy_layout(
        rows: &[Vec<view::Button>],
        station: &Option<String>,
    ) -> Vec<Vec<(String, Action)>> {
        rows.iter()
            .filter_map(|row| {
                let buttons: Vec<_> = row
                    .iter()
                    .filter_map(|(label, data)| {
                        let act = data.split('|').next()?;
                        let pagination = matches!(act, "sp" | "mp" | "gp" | "up")
                            && data.split('|').any(|p| p.starts_with("p="));
                        let label = match (label.as_str(), pagination) {
                            ("Назад", true) => "← Страница".into(),
                            ("Вперед", true) => "Страница →".into(),
                            ("Назад", false) => return None,
                            _ => label.clone(),
                        };
                        if data == "fc" {
                            return Some((
                                label,
                                Action::Open(Screen::Read("feedback_channel", String::new())),
                            ));
                        }
                        let replace = pagination
                            || matches!(
                                act,
                                "cr" | "co"
                                    | "fm"
                                    | "fcm"
                                    | "fcd"
                                    | "um"
                                    | "ua"
                                    | "ur"
                                    | "ub"
                                    | "ry"
                                    | "rn"
                            );
                        Some((
                            label,
                            Action::Legacy {
                                data: data.clone(),
                                replace,
                                station: station.clone(),
                            },
                        ))
                    })
                    .collect();
                (!buttons.is_empty()).then_some(buttons)
            })
            .collect()
    }
}
