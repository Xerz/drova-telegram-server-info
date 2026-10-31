from __future__ import annotations

from types import SimpleNamespace
from typing import Any, cast

import pytest
from aiogram import Bot
from aiogram.types import (
    ChatMemberAdministrator,
    ChatMemberOwner,
    MessageOriginChannel,
    MessageOriginHiddenUser,
)

from drova_bot.feedback_notifications.channels import ChannelAccessDenied, TelegramChannelGateway
from drova_bot.feedback_notifications.service import FeedbackService
from drova_bot.feedback_notifications.storage import FeedbackStore
from drova_bot.telegram.callbacks import CallbackSpec, parse_callback_data
from drova_bot.telegram.routers.feedback_channels import (
    channel_callback,
    channel_membership,
    channel_message,
)
from tests.test_feedback_channels import CHANNEL, FIXTURE, Gateway, bind
from tests.test_feedback_notifications import NOW
from tests.test_handlers import FakeCallback, FakeMessage, FakeUser


class Message(FakeMessage):
    def __init__(self, text: str | None = None) -> None:
        super().__init__(text)
        self.chat: Any = SimpleNamespace(id=101, type="private")
        self.from_user = SimpleNamespace(id=101)
        self.chat_shared: Any = None
        self.forward_origin: Any = None


@pytest.mark.asyncio
async def test_native_and_forward_handlers_and_reply_keyboard_cleanup(store: FeedbackStore) -> None:
    service = FeedbackService(store, Gateway(), clock=lambda: NOW)
    cb = FakeCallback(CallbackSpec(action="feedback_channel_begin").pack())
    cb.message = Message()
    cb.from_user = FakeUser(101)
    await channel_callback(cast(Any, cb), service)
    markup = cb.message.answers[0][1]["reply_markup"]
    request = markup.keyboard[0][0].request_chat
    assert request.chat_is_channel and request.bot_administrator_rights.can_post_messages
    assert len(cb.answers) == 1
    native = Message()
    native.chat_shared = SimpleNamespace(chat_id=CHANNEL, request_id=request.request_id)
    await channel_message(cast(Any, native), service)
    assert native.answers[0][1]["reply_markup"].remove_keyboard
    assert "Включить публикацию" in str(native.answers[1][1]["reply_markup"])
    draft = await store.wizard(101, 101, NOW)
    assert draft and draft.candidate_id == CHANNEL
    await service.begin_channel(101, 101)
    forwarded = Message()
    forwarded.forward_origin = MessageOriginChannel.model_validate(FIXTURE["forward_origin"])
    await channel_message(cast(Any, forwarded), service)
    assert "Все наши станции" in forwarded.answers[-1][0]
    draft = await store.wizard(101, 101, NOW)
    assert draft and draft.candidate_id == CHANNEL
    await service.begin_channel(101, 101)
    hidden = Message("@synthetic_reviews")
    hidden.forward_origin = MessageOriginHiddenUser(date=NOW, sender_user_name="Channel")
    await channel_message(cast(Any, hidden), service)
    draft = await store.wizard(101, 101, NOW)
    assert draft and draft.candidate_id is None


@pytest.mark.asyncio
async def test_callback_privacy_stale_buttons_all_actions_and_membership(
    store: FeedbackStore,
) -> None:
    service = await bind(store)
    for action in (
        "feedback_channel",
        "feedback_channel_back",
        "feedback_channel_mode",
        "feedback_channel_disconnect",
        "feedback_channel_cancel",
        "feedback_channel_confirm",
    ):
        cb = FakeCallback(CallbackSpec(action=action, control="off", draft_id="stale").pack())
        cb.message = Message()
        cb.from_user = FakeUser(202)
        await channel_callback(cast(Any, cb), service)
        assert len(cb.answers) == 1 and not cb.message.edits
    bot_member = ChatMemberAdministrator.model_validate(FIXTURE["bot_member"])
    event = SimpleNamespace(
        chat=SimpleNamespace(id=CHANNEL, type="channel"), new_chat_member=bot_member
    )
    await channel_membership(cast(Any, event), service)
    assert not (await store.settings(101, "channel")).suspended
    event.new_chat_member = bot_member.model_copy(update={"can_post_messages": False})
    await channel_membership(cast(Any, event), service)
    assert (await store.settings(101, "channel")).suspended == "permissions"
    event.new_chat_member = bot_member
    await channel_membership(cast(Any, event), service)
    assert (await store.settings(101, "channel")).suspended == "permissions"
    cb = FakeCallback(CallbackSpec(action="feedback_channel").pack())
    cb.message = Message()
    cb.from_user = FakeUser(101)
    await channel_callback(cast(Any, cb), service)
    assert len(cb.answers) == 1 and cb.message.edits
    rendered = (await service.channel_panel(101, 101)).rendered
    assert rendered.keyboard
    mode = parse_callback_data(rendered.keyboard.rows[0][0].callback_data)
    await service.channel_callback(101, 101, mode)
    state = await store.settings(101, "channel")
    assert not state.suspended and not state.initialized
    await service.channel_callback(101, 101, mode)
    assert (await store.settings(101, "channel")).generation == state.generation
    panel = (await service.channel_panel(101, 101)).rendered
    assert panel.keyboard
    off = parse_callback_data(panel.keyboard.rows[0][1].callback_data)
    await service.channel_callback(101, 101, off)
    assert not (await store.settings(101, "channel")).enabled
    panel = (await service.channel_panel(101, 101)).rendered
    assert panel.keyboard
    disconnect = parse_callback_data(panel.keyboard.rows[2][0].callback_data)
    await service.channel_callback(101, 101, disconnect)
    assert (await store.settings(101, "channel")).target_chat_id is None
    await service.channel_callback(101, 101, mode)
    assert (await store.settings(101, "channel")).target_chat_id is None


@pytest.mark.asyncio
async def test_gateway_reads_real_types_and_requires_both_publication_permissions() -> None:
    class FakeBot:
        def __init__(self) -> None:
            self.channel_type = "channel"
            self.bot_member: Any = ChatMemberAdministrator.model_validate(FIXTURE["bot_member"])
            self.user_member: Any = ChatMemberOwner.model_validate(FIXTURE["owner_member"])
            self.calls: list[Any] = []

        async def me(self) -> Any:
            return SimpleNamespace(id=999)

        async def get_chat(self, target: int, **kwargs: Any) -> Any:
            self.calls.append(("chat", target))
            return SimpleNamespace(id=target, type=self.channel_type, title="Отзывы")

        async def get_chat_member(self, target: int, user: int, **kwargs: Any) -> Any:
            self.calls.append(("member", target, user))
            return self.bot_member if user == 999 else self.user_member

    bot = FakeBot()
    gateway = TelegramChannelGateway(cast(Bot, bot))
    for target in (CHANNEL, FIXTURE["private_channel"]["id"]):
        assert (await gateway.validate(target, 101)).id == target
    assert ("member", CHANNEL, 999) in bot.calls and ("member", CHANNEL, 101) in bot.calls
    bot.user_member = bot.bot_member.model_copy(update={"can_post_messages": False})
    with pytest.raises(ChannelAccessDenied):
        await gateway.validate(CHANNEL, 101)
    bot.user_member = ChatMemberOwner.model_validate(FIXTURE["owner_member"])
    bot.bot_member = bot.bot_member.model_copy(update={"can_post_messages": False})
    with pytest.raises(ChannelAccessDenied):
        await gateway.validate(CHANNEL, 101)
    bot.channel_type = "supergroup"
    with pytest.raises(ChannelAccessDenied):
        await gateway.validate(CHANNEL, 101)


@pytest.mark.asyncio
async def test_panel_delivery_disables_previews_and_plain_fallback_strips_link_markup(
    store: FeedbackStore,
) -> None:
    from drova_bot.telegram.delivery import answer_rendered

    service = await bind(store)
    message = Message()
    message.fail_html_once = True
    await answer_rendered(cast(Any, message), (await service.channel_panel(101, 101)).rendered)
    text, options = message.answers[-1]
    assert options["parse_mode"] is None
    assert options["link_preview_options"].is_disabled
    assert "<a href=" not in text and "<b>" not in text
    assert "https://drova.io/stations/demo" in text


@pytest.mark.asyncio
async def test_channel_input_filters_do_not_capture_commands_or_groups_and_allow_expired_cancel(
    store: FeedbackStore,
) -> None:
    from datetime import timedelta

    from drova_bot.telegram.routers.feedback_channels import _ChannelInput

    now = NOW
    service = FeedbackService(store, Gateway(), clock=lambda: now)
    handler_filter = _ChannelInput()
    message = Message("обычный текст")
    assert not await handler_filter(cast(Any, message), service)
    await service.begin_channel(101, 101)
    assert await handler_filter(cast(Any, message), service)
    message.text = "/feedback_notifications"
    assert not await handler_filter(cast(Any, message), service)
    message.text = "Отмена"
    now += timedelta(minutes=16)
    assert await handler_filter(cast(Any, message), service)
    await channel_message(cast(Any, message), service)
    assert message.answers[0][1]["reply_markup"].remove_keyboard
    message.chat.type = "supergroup"
    assert not await handler_filter(cast(Any, message), service)
