"""Private channel setup and independent feedback settings."""

from collections.abc import Callable
from dataclasses import dataclass
from datetime import UTC, datetime

from sqlalchemy.exc import IntegrityError

from drova_bot.feedback_notifications.channels import ChannelAccessDenied, ChannelGateway
from drova_bot.feedback_notifications.models import ChannelAlreadyBound, StaleFeedbackContext
from drova_bot.feedback_notifications.renderers import (
    render_channel_panel,
    render_channel_preview,
    render_panel,
)
from drova_bot.feedback_notifications.storage import FeedbackStore
from drova_bot.telegram.callbacks import CallbackSpec, ParsedCallback
from drova_bot.telegram.keyboards import ButtonSpec, KeyboardSpec
from drova_bot.telegram.renderers import RenderedMessage, render_error

STALE = "Этот выбор устарел. Откройте «Канал отзывов» и начните заново."
RIGHTS = "Не удалось проверить канал или права. Нужны права публикации у вас и бота."
TEMPORARY = "Telegram временно недоступен. Попробуйте ещё раз."


@dataclass(frozen=True, slots=True)
class ChannelView:
    rendered: RenderedMessage
    request_id: int | None = None
    nonce: str | None = None
    clear_keyboard: bool = False


def _error(text: str) -> ChannelView:
    return ChannelView(
        RenderedMessage(
            text,
            KeyboardSpec(
                [[ButtonSpec("Канал отзывов", CallbackSpec(action="feedback_channel").pack())]]
            ),
        ),
        clear_keyboard=text == STALE,
    )


class FeedbackService:
    def __init__(
        self,
        store: FeedbackStore,
        channel_gateway: ChannelGateway | None = None,
        *,
        clock: Callable[[], datetime] | None = None,
    ) -> None:
        self.store = store
        self.channel_gateway = channel_gateway
        self.clock = clock or (lambda: datetime.now(UTC))

    async def panel(self, chat_id: int) -> RenderedMessage:
        if not await self.store.connected(chat_id):
            return render_error("not_connected")
        return render_panel(
            await self.store.settings(chat_id), await self.store.settings(chat_id, "channel")
        )

    async def set_enabled(self, chat_id: int, enabled: bool) -> RenderedMessage:
        if not await self.store.connected(chat_id):
            return render_error("not_connected")
        await self.store.set_enabled(chat_id, enabled)
        return await self.panel(chat_id)

    async def _guard(self, chat_id: int, user_id: int) -> ChannelView | None:
        if chat_id != user_id or chat_id <= 0:
            return _error("Управление каналом доступно только в личном чате с ботом.")
        if not await self.store.connected(chat_id):
            return ChannelView(render_error("not_connected"), clear_keyboard=True)
        return None

    async def channel_panel(self, chat_id: int, user_id: int) -> ChannelView:
        if error := await self._guard(chat_id, user_id):
            return error
        return ChannelView(render_channel_panel(await self.store.settings(chat_id, "channel")))

    async def begin_channel(self, chat_id: int, user_id: int) -> ChannelView:
        if error := await self._guard(chat_id, user_id):
            return error
        draft = await self.store.begin_wizard(chat_id, user_id, self.clock())
        return ChannelView(
            RenderedMessage(
                "<b>Подключение канала отзывов</b>\n\n"
                "Нажмите «Выбрать канал» и разрешите боту публиковать сообщения.\n"
                "Или добавьте бота администратором с правом публикации и перешлите сюда сообщение "
                "из канала.\n\nПосле выбора покажу предпросмотр. "
                "В канал пока ничего не отправляется."
            ),
            request_id=draft.request_id,
            nonce=draft.nonce,
        )

    async def select_channel(
        self,
        chat_id: int,
        user_id: int,
        channel_id: int,
        *,
        request_id: int | None = None,
    ) -> ChannelView:
        if error := await self._guard(chat_id, user_id):
            return error
        draft = await self.store.wizard(chat_id, user_id, self.clock())
        if not draft or (request_id is not None and request_id != draft.request_id):
            return _error(STALE)
        if self.channel_gateway is None:
            return _error(TEMPORARY)
        try:
            channel = await self.channel_gateway.validate(channel_id, user_id)
            preview_nonce = await self.store.select_candidate(
                chat_id, user_id, draft.nonce, channel.id, channel.title, self.clock()
            )
        except ChannelAccessDenied:
            return _error(RIGHTS)
        except StaleFeedbackContext:
            return _error(STALE)
        except Exception:
            return _error(TEMPORARY)
        settings = await self.store.settings(chat_id, "channel")
        return ChannelView(
            render_channel_preview(channel.title, settings, preview_nonce),
            clear_keyboard=True,
        )

    async def confirm_channel(self, chat_id: int, user_id: int, nonce: str | None) -> ChannelView:
        if error := await self._guard(chat_id, user_id):
            return error
        draft = await self.store.wizard(chat_id, user_id, self.clock())
        if not draft or draft.nonce != nonce or draft.candidate_id is None:
            return _error(STALE)
        if self.channel_gateway is None:
            return _error(TEMPORARY)
        try:
            channel = await self.channel_gateway.validate(draft.candidate_id, user_id)
            await self.store.confirm_candidate(
                chat_id, user_id, draft.nonce, channel.id, channel.title, self.clock()
            )
        except ChannelAccessDenied:
            return _error(RIGHTS)
        except StaleFeedbackContext:
            return _error(STALE)
        except (ChannelAlreadyBound, IntegrityError):
            return _error("Этот канал уже подключён к другому профилю мерчанта.")
        except Exception:
            return _error(TEMPORARY)
        return ChannelView(
            render_channel_panel(await self.store.settings(chat_id, "channel")),
            clear_keyboard=True,
        )

    async def cancel_channel(
        self,
        chat_id: int,
        user_id: int,
        nonce: str | None = None,
    ) -> ChannelView:
        if error := await self._guard(chat_id, user_id):
            return error
        if nonce is not None:
            draft = await self.store.wizard(chat_id, user_id, self.clock())
            if draft is None or draft.nonce != nonce:
                return _error(STALE)
        try:
            await self.store.cancel_wizard(chat_id, user_id, nonce)
        except StaleFeedbackContext:
            return _error(STALE)
        return ChannelView(
            render_channel_panel(await self.store.settings(chat_id, "channel")),
            clear_keyboard=True,
        )

    async def set_channel_enabled(
        self,
        chat_id: int,
        user_id: int,
        enabled: bool,
        revision: str | None,
    ) -> ChannelView:
        if error := await self._guard(chat_id, user_id):
            return error
        settings = await self.store.settings(chat_id, "channel")
        if (
            settings.target_chat_id is None
            or revision is None
            or revision != f"{settings.destination_id}-{settings.generation}"
        ):
            return _error(STALE)
        try:
            if enabled:
                if self.channel_gateway is None:
                    return _error(TEMPORARY)
                await self.channel_gateway.validate(settings.target_chat_id, user_id)
            await self.store.set_enabled(chat_id, enabled, "channel", revision=revision)
        except ChannelAccessDenied:
            await self.store.suspend_channel_target(
                settings.target_chat_id, owner_chat_id=chat_id, revision=revision
            )
            return _error(RIGHTS)
        except StaleFeedbackContext:
            return _error(STALE)
        except Exception:
            return _error(TEMPORARY)
        return await self.channel_panel(chat_id, user_id)

    async def disconnect_channel(
        self,
        chat_id: int,
        user_id: int,
        revision: str | None = None,
    ) -> ChannelView:
        if error := await self._guard(chat_id, user_id):
            return error
        try:
            await self.store.disconnect_channel(chat_id, revision)
        except StaleFeedbackContext:
            return _error(STALE)
        return ChannelView(
            render_channel_panel(await self.store.settings(chat_id, "channel")),
            clear_keyboard=True,
        )

    async def channel_callback(
        self,
        chat_id: int,
        user_id: int,
        callback: ParsedCallback,
    ) -> ChannelView:
        action = callback.action
        if action == "feedback_channel_begin":
            return await self.begin_channel(chat_id, user_id)
        if action == "feedback_channel_confirm":
            return await self.confirm_channel(chat_id, user_id, callback.draft_id)
        if action == "feedback_channel_cancel":
            if callback.draft_id is None:
                return _error(STALE)
            return await self.cancel_channel(chat_id, user_id, callback.draft_id)
        if action == "feedback_channel_mode" and callback.control in {"on", "off"}:
            return await self.set_channel_enabled(
                chat_id, user_id, callback.control == "on", callback.draft_id
            )
        if action == "feedback_channel_disconnect":
            if callback.draft_id is None:
                return _error(STALE)
            return await self.disconnect_channel(chat_id, user_id, callback.draft_id)
        if action == "feedback_channel_back":
            if error := await self._guard(chat_id, user_id):
                return error
            return ChannelView(await self.panel(chat_id))
        return await self.channel_panel(chat_id, user_id)
