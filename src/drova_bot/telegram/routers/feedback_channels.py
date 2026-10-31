"""Private feedback setup inputs and channel membership changes."""

from typing import cast

from aiogram import F, Router
from aiogram.filters import Filter
from aiogram.types import (
    CallbackQuery,
    ChatAdministratorRights,
    ChatMemberUpdated,
    KeyboardButton,
    KeyboardButtonRequestChat,
    Message,
    MessageOriginChannel,
    ReplyKeyboardMarkup,
    ReplyKeyboardRemove,
)

from drova_bot.feedback_notifications.channels import can_publish
from drova_bot.feedback_notifications.service import ChannelView, FeedbackService
from drova_bot.telegram.callbacks import InvalidCallbackData, parse_callback_data
from drova_bot.telegram.delivery import (
    CallbackEditOutcome,
    answer_rendered,
    edit_or_answer_rendered,
)


class _ChannelCallback(Filter):
    async def __call__(self, query: CallbackQuery) -> bool:
        try:
            return parse_callback_data(query.data).action.startswith("feedback_channel")
        except InvalidCallbackData:
            return False


class _ChannelInput(Filter):
    async def __call__(self, message: Message, feedback_service: FeedbackService) -> bool:
        if message.chat.type != "private" or message.from_user is None:
            return False
        if message.chat_shared or isinstance(message.forward_origin, MessageOriginChannel):
            return True
        if message.text and message.text.startswith("/"):
            return False
        if message.text == "Отмена":
            return await feedback_service.store.has_wizard(message.chat.id, message.from_user.id)
        return (
            await feedback_service.store.wizard(
                message.chat.id, message.from_user.id, feedback_service.clock()
            )
            is not None
        )


def build_channel_router() -> Router:
    router = Router(name="feedback_channels")
    router.callback_query.register(channel_callback, _ChannelCallback())
    router.message.register(channel_message, _ChannelInput())
    router.my_chat_member.register(channel_membership, F.chat.type == "channel")
    return router


def _picker(request_id: int) -> ReplyKeyboardMarkup:
    rights = ChatAdministratorRights(
        is_anonymous=False,
        can_manage_chat=True,
        can_delete_messages=False,
        can_manage_video_chats=False,
        can_restrict_members=False,
        can_promote_members=False,
        can_change_info=False,
        can_invite_users=False,
        can_post_messages=True,
        can_post_stories=False,
        can_edit_stories=False,
        can_delete_stories=False,
    )
    return ReplyKeyboardMarkup(
        keyboard=[
            [
                KeyboardButton(
                    text="Выбрать канал",
                    request_chat=KeyboardButtonRequestChat(
                        request_id=request_id,
                        chat_is_channel=True,
                        user_administrator_rights=rights,
                        bot_administrator_rights=rights,
                        request_title=True,
                    ),
                )
            ],
            [KeyboardButton(text="Отмена")],
        ],
        resize_keyboard=True,
        one_time_keyboard=True,
    )


async def _clear_keyboard(message: Message) -> None:
    await message.answer("Выбор канала завершён.", reply_markup=ReplyKeyboardRemove())


async def _send_view(message: Message, view: ChannelView) -> None:
    if view.request_id is not None:
        await message.answer(
            view.rendered.text, parse_mode="HTML", reply_markup=_picker(view.request_id)
        )
        return
    if view.clear_keyboard:
        await _clear_keyboard(message)
    await answer_rendered(message, view.rendered)


async def channel_message(message: Message, feedback_service: FeedbackService) -> None:
    if (
        message.chat.type != "private"
        or message.from_user is None
        or message.chat.id != message.from_user.id
    ):
        return
    if message.chat_shared is not None:
        view = await feedback_service.select_channel(
            message.chat.id,
            message.from_user.id,
            message.chat_shared.chat_id,
            request_id=message.chat_shared.request_id,
        )
    elif isinstance(message.forward_origin, MessageOriginChannel):
        view = await feedback_service.select_channel(
            message.chat.id,
            message.from_user.id,
            message.forward_origin.chat.id,
        )
    elif message.text == "Отмена":
        view = await feedback_service.cancel_channel(message.chat.id, message.from_user.id)
    else:
        await message.answer(
            "Нажмите «Выбрать канал» или перешлите сообщение непосредственно из канала. "
            "Для выхода нажмите «Отмена»."
        )
        return
    await _send_view(message, view)


async def channel_callback(callback: CallbackQuery, feedback_service: FeedbackService) -> None:
    if (
        callback.message is None
        or callback.message.chat.type != "private"
        or callback.message.chat.id != callback.from_user.id
    ):
        await callback.answer("Откройте настройки в личном чате с ботом.", show_alert=True)
        return
    message = cast(Message, callback.message)
    parsed = parse_callback_data(callback.data)
    view = await feedback_service.channel_callback(message.chat.id, callback.from_user.id, parsed)
    if view.request_id is not None:
        await _send_view(message, view)
        await callback.answer()
        return
    if view.clear_keyboard:
        await _clear_keyboard(message)
    outcome = await edit_or_answer_rendered(callback, view.rendered)
    if outcome is not CallbackEditOutcome.ANSWERED_AS_ALERT:
        await callback.answer(
            "Ничего не изменилось." if outcome is CallbackEditOutcome.UNCHANGED else None
        )


async def channel_membership(event: ChatMemberUpdated, feedback_service: FeedbackService) -> None:
    if event.chat.type == "channel" and not can_publish(event.new_chat_member):
        await feedback_service.store.suspend_channel_target(event.chat.id)
