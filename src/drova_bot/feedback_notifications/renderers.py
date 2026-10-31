"""Pure bounded HTML notifications and same-account example panels."""

from collections.abc import Mapping, Sequence
from datetime import UTC, datetime, timedelta
from html import escape
from urllib.parse import quote

from drova_bot.domain.formatters import datetime_from_ms, format_session_duration
from drova_bot.domain.models import Session
from drova_bot.feedback_notifications.models import ClientUsage, FeedbackSettings, RecipientKind
from drova_bot.telegram.callbacks import CallbackSpec
from drova_bot.telegram.keyboards import ButtonSpec, KeyboardSpec
from drova_bot.telegram.renderers import RenderedMessage

MESSAGE_LIMIT = 3500


def rating_stars(score: int | None) -> str:
    if type(score) is not int or not 1 <= score <= 5:
        return "Оценка не указана"
    return "⭐" * score + "☆" * (5 - score)


def client_usage(
    session: Session, sessions: Sequence[Session], *, now: datetime
) -> ClientUsage | None:
    if not session.client_id:
        return None
    end = int(now.timestamp() * 1000)
    start = int((now - timedelta(days=30)).timestamp() * 1000)
    total = station_total = 0
    for item in sessions:
        if item.client_id != session.client_id:
            continue
        finish = item.finished_on_ms if item.finished_on_ms is not None else end
        duration = max(0, min(finish, end) - max(item.created_on_ms, start))
        total += duration
        if item.server_id == session.server_id:
            station_total += duration
    incomplete = len(sessions) >= 1000 and min(s.created_on_ms for s in sessions) > start
    return ClientUsage(total // 1000, station_total // 1000, incomplete)


def _hours(seconds: int) -> str:
    return f"{seconds // 3600} ч {seconds // 60 % 60:02} мин"


def _units(text: str) -> int:
    return len(text.encode("utf-16-le")) // 2


def render_notification(
    session: Session,
    sessions: Sequence[Session],
    station_names: Mapping[str, str],
    product_titles: Mapping[str, str],
    *,
    now: datetime,
    timezone: str,
    recipient: RecipientKind = "personal",
) -> list[str]:
    start = datetime_from_ms(session.created_on_ms, timezone)
    finish_ms = (
        session.finished_on_ms
        if session.finished_on_ms is not None
        else int(now.timestamp() * 1000)
    )
    finish = datetime_from_ms(finish_ms, timezone)
    station = escape(station_names.get(session.server_id, "Станция неизвестна")[:160])
    game = escape(product_titles.get(session.product_id, "Неизвестная игра")[:160])
    client = f"…{session.client_id[-6:]}" if session.client_id else "неизвестен"
    billing = {"subscription": "подписка", "prepaid": "предоплата", "trial": "пробная"}
    duration = format_session_duration(max(0, (finish_ms - session.created_on_ms) // 1000))
    url = f"https://drova.io/stations/{quote(session.server_id, safe='')}"
    prefix = (
        f'<b>Новый отзыв</b>\n\n<b><a href="{url}">{station}</a></b>\n'
        f"{game} · клиент <code>{escape(client)}</code>\n"
        f"{start:%d.%m %H:%M} → {finish:%d.%m %H:%M}\n"
        f"{duration} · {escape(billing.get(session.billing_type or '', 'тип оплаты неизвестен'))}"
        f"\n{rating_stars(session.score)}\nКомментарий:\n"
    )
    usage = client_usage(session, sessions, now=now)
    if usage is None:
        suffix = "\n\nСтатистика клиента недоступна."
    else:
        qualifier = "не менее " if usage.incomplete else ""
        pronoun = "наши" if recipient == "channel" else "ваши"
        suffix = (
            "\n\n<b>Этот клиент за последние 30 дней</b>\n"
            f"Все {pronoun} станции: {qualifier}{_hours(usage.total_seconds)}\n"
            f"Эта станция: {qualifier}{_hours(usage.station_seconds)}"
        )
    comment = (
        session.score_text
        if session.score_text and session.score_text.strip()
        else "Комментарий не оставлен"
    )
    continuation = "<b>Отзыв · продолжение</b>\n"
    parts: list[str] = []
    chunk = ""
    budget = MESSAGE_LIMIT - _units(prefix + suffix)
    used = 0
    for char in comment:
        encoded = escape(char)
        length = _units(encoded)
        if used + length > budget:
            parts.append(prefix + chunk + suffix if not parts else continuation + chunk)
            chunk, used = "", 0
            budget = MESSAGE_LIMIT - _units(continuation)
        chunk += encoded
        used += length
    parts.append(prefix + chunk + suffix if not parts else continuation + chunk)
    return parts


def _example(settings: FeedbackSettings, recipient: RecipientKind) -> str:
    if settings.example_text:
        return "<b>Пример уведомления</b>\n\n" + settings.example_text
    demo = Session(
        uuid="demo",
        server_id="demo",
        merchant_id="demo",
        product_id="demo",
        client_id="demo-123456",
        creator_ip=None,
        created_on_ms=1767294000000,
        finished_on_ms=1767297600000,
        billing_type="subscription",
        score=3,
        score_text="Спасибо за игру!",
    )
    text = render_notification(
        demo,
        [demo],
        {"demo": "Станция 1"},
        {"demo": "Игра"},
        now=datetime(2026, 1, 1, 21, tzinfo=UTC),
        timezone="Asia/Yekaterinburg",
        recipient=recipient,
    )[0]
    return "<b>Демонстрационный пример · вымышленные данные</b>\n\n" + text


def _state(settings: FeedbackSettings) -> str:
    return (
        "приостановлены"
        if settings.enabled and settings.suspended
        else ("включены" if settings.enabled else "выключены")
    )


def _suspension(settings: FeedbackSettings) -> list[str]:
    if not settings.enabled:
        return []
    if settings.suspended == "auth":
        return ["Обновите токен через /token или нажмите «Включить»."]
    if settings.suspended == "permissions":
        return ["Проверьте права публикации у вас и бота в канале и нажмите «Включить»."]
    if settings.suspended:
        return ["Разблокируйте бота и нажмите «Включить»."]
    return []


def _button(
    text: str, action: str, *, control: str | None = None, draft_id: str | None = None
) -> ButtonSpec:
    return ButtonSpec(text, CallbackSpec(action=action, control=control, draft_id=draft_id).pack())


def render_panel(
    settings: FeedbackSettings, channel: FeedbackSettings | None = None
) -> RenderedMessage:
    channel = channel or FeedbackSettings(kind="channel")
    lines = [
        "<b>Уведомления об отзывах</b>",
        f"Сейчас: {_state(settings)}",
        "",
        "Новые оценки и комментарии после сессий на всех ваших станциях.",
        *_suspension(settings),
        "",
        f"Канал: {escape(channel.title or 'не подключён')}"
        + (f" · {_state(channel)}" if channel.target_chat_id is not None else ""),
        "",
        _example(settings, "personal"),
    ]
    return RenderedMessage(
        "\n".join(lines),
        KeyboardSpec(
            [
                [
                    _button("Включить", "feedback_notifications_mode", control="on"),
                    _button("Выключить", "feedback_notifications_mode", control="off"),
                ],
                [_button("Канал отзывов", "feedback_channel")],
            ]
        ),
        disable_link_preview=True,
    )


def render_channel_panel(settings: FeedbackSettings) -> RenderedMessage:
    lines = ["<b>Канал отзывов</b>"]
    rows: list[list[ButtonSpec]] = []
    if settings.target_chat_id is None:
        lines += ["Канал не подключён."]
        rows += [[_button("Подключить канал", "feedback_channel_begin")]]
    else:
        lines += [
            escape(settings.title or "Канал"),
            f"Сейчас: {_state(settings)}",
            *_suspension(settings),
        ]
        revision = f"{settings.destination_id}-{settings.generation}"
        rows += [
            [
                _button("Включить", "feedback_channel_mode", control="on", draft_id=revision),
                _button("Выключить", "feedback_channel_mode", control="off", draft_id=revision),
            ],
            [_button("Сменить канал", "feedback_channel_begin")],
            [_button("Отключить канал", "feedback_channel_disconnect", draft_id=revision)],
        ]
    lines += [
        "",
        "Все новые отзывы о наших станциях публикуются автоматически.",
        "Реакции можно включить в настройках канала.",
        "",
        _example(settings, "channel"),
    ]
    rows += [[_button("Назад", "feedback_channel_back")]]
    return RenderedMessage("\n".join(lines), KeyboardSpec(rows), disable_link_preview=True)


def render_channel_preview(title: str, settings: FeedbackSettings, nonce: str) -> RenderedMessage:
    return RenderedMessage(
        "<b>Подключение канала отзывов</b>\n"
        + escape(title)
        + "\n\n"
        + _example(settings, "channel")
        + "\n\nПосле включения будут публиковаться только новые отзывы.",
        KeyboardSpec(
            [
                [_button("Включить публикацию", "feedback_channel_confirm", draft_id=nonce)],
                [_button("Выбрать другой", "feedback_channel_begin")],
                [_button("Отмена", "feedback_channel_cancel", draft_id=nonce)],
            ]
        ),
        disable_link_preview=True,
    )
