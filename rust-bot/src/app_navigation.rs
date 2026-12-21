#[cfg(test)]
mod tests {
    use super::*;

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
    Read(&'static str),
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

type Selection = Option<Option<String>>;

fn transition(screens: &[Screen], action: &Action) -> Option<(Vec<Screen>, Selection)> {
    let mut next = screens.to_vec();
    let mut selection = None;
    match action {
        Action::Open(screen) => next.push(screen.clone()),
        Action::Refresh => {}
        Action::Legacy { .. } | Action::Inactive => return None,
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
    pub(super) async fn open_navigation(&mut self, chat: i64, cmd: &str, args: &str) -> Result<()> {
        let profile = self.store.profile(chat)?;
        let mut screens = vec![Screen::Main];
        if cmd != "start" {
            screens.push(Screen::Sessions {
                short: cmd == "sessions_short" || args == "short",
                page: 0,
                station: profile.station.clone(),
            });
        }
        self.render_navigation(chat, None, profile.owner, screens, None)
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
            // Consume the exact action before invoking the legacy handler. Back only
            // restores a snapshot and cannot repeat a mutation or a confirmation.
            if let Some(active) = self.nav.get_mut(&(chat, msg)) {
                active.actions[index] = Action::Inactive;
            }
            let Out::Text(view) = self.handle_callback(chat, data).await? else {
                return Ok(());
            };
            let mut screens = frame.screens;
            if *replace {
                screens.pop();
            }
            screens.push(Screen::Cached {
                text: view.text,
                rows: view.rows,
                station: self.store.profile(chat)?.station,
            });
            return self
                .render_navigation(chat, Some(msg), frame.owner, screens, None)
                .await;
        }
        let Some((screens, selection)) = transition(&frame.screens, action) else {
            return Ok(());
        };
        self.render_navigation(chat, Some(msg), frame.owner, screens, selection)
            .await
    }

    async fn render_navigation(
        &mut self,
        chat: i64,
        message: Option<i64>,
        owner_at_open: Option<String>,
        mut screens: Vec<Screen>,
        selection: Selection,
    ) -> Result<()> {
        let profile = self.store.profile(chat)?;
        if profile.owner != owner_at_open {
            return Ok(());
        }
        let screen = screens.last_mut().context("missing navigation screen")?;
        let rendered = self.navigation_view(chat, screen, &profile).await;
        let (mut output, layout) = match rendered {
            Ok(view) => {
                if let Some(selected) = selection {
                    if profile.token.is_none() || profile.owner.is_none() {
                        return Ok(());
                    }
                    self.store.select(chat, selected.as_deref())?;
                }
                view
            }
            // Keep the original picker revision available after a failed validation
            // or fetch; do not write a preference that was not successfully checked.
            Err(_) if selection.is_some() => return Ok(()),
            Err(err) => {
                let message = if err.downcast_ref::<Rejected>().is_some_and(|e| {
                    matches!(e.0, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
                }) {
                    UNAUTHORIZED
                } else {
                    view::UNAVAILABLE
                };
                (
                    View::from(message),
                    vec![vec![("Обновить".into(), Action::Refresh)]],
                )
            }
        };
        let mut layout = layout;
        if screens.len() > 1 {
            layout.push(vec![("Назад".into(), Action::Back)]);
        }
        self.counter = self.counter.wrapping_add(1);
        let revision = self.counter;
        let mut actions = Vec::new();
        output.rows = layout
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|(label, action)| {
                        let code = format!("nv|{revision}|{}", actions.len());
                        actions.push(action);
                        button(label, code)
                    })
                    .collect()
            })
            .collect();

        // A navigated screen must stay in the same message: never fall back to sendMessage
        // after an edit failure. Install the new revision only after an acknowledged edit.
        let mut payload = json!({"chat_id":chat,"text":output.text,"parse_mode":"HTML",
            "reply_markup":output.keyboard(),"link_preview_options":{"is_disabled":true}});
        let result = if let Some(message) = message {
            payload["message_id"] = message.into();
            self.telegram.call("editMessageText", &payload).await?
        } else {
            self.telegram.call("sendMessage", &payload).await?
        };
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
    ) -> Result<(View, Vec<Vec<(String, Action)>>)> {
        if let Screen::Read(cmd) = screen {
            let Out::Text(view) = self.handle(chat, cmd, "", 0).await? else {
                return Ok((View::default(), vec![]));
            };
            let mut rows = Self::legacy_layout(&view.rows, &profile.station);
            if *cmd == "account_menu" {
                rows = vec![
                    vec![("Баланс минут".into(), Action::Open(Screen::Read("account")))],
                    vec![("Статистика".into(), Action::Open(Screen::Read("usage")))],
                    vec![("Промокоды".into(), Action::Open(Screen::Read("promocodes")))],
                ];
            }
            return Ok((view, rows));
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
        let mut client = self.drova(token);
        let result = async {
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
                            Action::Open(Screen::Read("current")),
                        )],
                        vec![(
                            "Меню аккаунта".into(),
                            Action::Open(Screen::Read("account_menu")),
                        )],
                        vec![(
                            "Обновления игр".into(),
                            Action::Open(Screen::Read("game_updates")),
                        )],
                        vec![(
                            "Уведомления об отзывах".into(),
                            Action::Open(Screen::Read("feedback_notifications")),
                        )],
                    ],
                )),
                Screen::Picker(page) => {
                    *page = (*page).min(stations.len().saturating_sub(1) / 8);
                    let mut rows = vec![vec![("Все станции".into(), Action::Select(None))]];
                    for station in stations.iter().skip(8 * *page).take(8) {
                        rows.push(vec![(
                            station.name.clone(),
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
                Screen::Read(_) | Screen::Cached { .. } => unreachable!(),
            }
        }
        .await;
        self.save_renewed(chat, token, &client.token)?;
        result
    }
    fn station_bound(data: &str) -> bool {
        matches!(
            data.split('|').next().unwrap_or_default(),
            "mg" | "mx"
                | "gp"
                | "gs"
                | "gh"
                | "gw"
                | "gt"
                | "ga"
                | "rp"
                | "rd"
                | "ru"
                | "ry"
                | "rn"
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
