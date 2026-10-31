"""Read-only Telegram channel identity and publication permission gateway."""

from dataclasses import dataclass
from typing import Protocol

from aiogram import Bot
from aiogram.exceptions import TelegramBadRequest, TelegramForbiddenError
from aiogram.types import ChatMember, ChatMemberAdministrator, ChatMemberOwner


class ChannelAccessDenied(Exception):
    """The selected channel or the required publication rights are unavailable."""


@dataclass(frozen=True, slots=True)
class ChannelInfo:
    id: int
    title: str


class ChannelGateway(Protocol):
    async def validate(self, channel_id: int, user_id: int) -> ChannelInfo: ...


def can_publish(member: ChatMember) -> bool:
    return isinstance(member, ChatMemberOwner) or (
        isinstance(member, ChatMemberAdministrator) and member.can_post_messages is True
    )


class TelegramChannelGateway:
    def __init__(self, bot: Bot) -> None:
        self.bot = bot

    async def validate(self, channel_id: int, user_id: int) -> ChannelInfo:
        try:
            chat = await self.bot.get_chat(channel_id, request_timeout=15)
            if chat.type != "channel":
                raise ChannelAccessDenied()
            bot_user = await self.bot.me()
            bot_member = await self.bot.get_chat_member(channel_id, bot_user.id, request_timeout=15)
            user_member = await self.bot.get_chat_member(channel_id, user_id, request_timeout=15)
            if not can_publish(bot_member) or not can_publish(user_member):
                raise ChannelAccessDenied()
            return ChannelInfo(chat.id, chat.title or "Канал")
        except (TelegramBadRequest, TelegramForbiddenError) as exc:
            raise ChannelAccessDenied() from exc
