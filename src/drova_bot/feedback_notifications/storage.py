"""Guarded shared scans, independent recipients and durable private setup."""

import asyncio
import secrets
from collections.abc import Mapping, Sequence
from datetime import datetime

from sqlalchemy import delete, select, update
from sqlalchemy.ext.asyncio import AsyncSession, async_sessionmaker

from drova_bot.domain.models import CatalogProduct, Station
from drova_bot.feedback_notifications.models import (
    ChannelAlreadyBound,
    ChannelDraft,
    DeliveryPart,
    FeedbackSettings,
    PollContext,
    RecipientKind,
    StaleFeedbackContext,
)
from drova_bot.feedback_notifications.tables import (
    FeedbackDestinationRow,
    FeedbackPartRow,
    FeedbackSeenRow,
    FeedbackSubscriptionRow,
    FeedbackWizardRow,
)
from drova_bot.storage.database import ChatProfileRow
from drova_bot.storage.encryption import TokenEncryptor
from drova_bot.storage.locks import chat_lock
from drova_bot.storage.repositories import ProductCacheRepository, StationCacheRepository


async def reset_feedback(session: AsyncSession, chat_id: int) -> None:
    for table in (
        FeedbackWizardRow,
        FeedbackPartRow,
        FeedbackSeenRow,
        FeedbackDestinationRow,
        FeedbackSubscriptionRow,
    ):
        await session.execute(delete(table).where(table.chat_id == chat_id))


async def feedback_credentials_changed(
    session: AsyncSession, chat_id: int, account_id: str
) -> None:
    row = await session.get(FeedbackSubscriptionRow, chat_id)
    if row is None:
        return
    if row.account_id != account_id:
        await reset_feedback(session, chat_id)
    else:
        row.generation += 1
        if row.suspended == "auth":
            row.suspended = None


class FeedbackStore:
    def __init__(
        self, session_factory: async_sessionmaker[AsyncSession], encryptor: TokenEncryptor
    ) -> None:
        self.session_factory = session_factory
        self.encryptor = encryptor
        self._write_lock = asyncio.Lock()

    @staticmethod
    async def _profile(session: AsyncSession, chat_id: int) -> ChatProfileRow | None:
        row = await session.get(ChatProfileRow, chat_id)
        return row if row and row.drova_user_id and row.encrypted_proxy_token else None

    async def connected(self, chat_id: int) -> bool:
        async with self.session_factory() as session:
            return await self._profile(session, chat_id) is not None

    @staticmethod
    async def _destination(
        session: AsyncSession, chat_id: int, kind: RecipientKind
    ) -> FeedbackDestinationRow | None:
        result = await session.scalars(
            select(FeedbackDestinationRow).where(
                FeedbackDestinationRow.chat_id == chat_id, FeedbackDestinationRow.kind == kind
            )
        )
        return result.one_or_none()

    @staticmethod
    async def _source(session: AsyncSession, profile: ChatProfileRow) -> FeedbackSubscriptionRow:
        source = await session.get(FeedbackSubscriptionRow, profile.telegram_chat_id)
        if source is None:
            source = FeedbackSubscriptionRow(
                chat_id=profile.telegram_chat_id,
                account_id=profile.drova_user_id or "",
                generation=0,
            )
            session.add(source)
            await session.flush()
        return source

    async def settings(self, chat_id: int, kind: RecipientKind = "personal") -> FeedbackSettings:
        async with self.session_factory() as session:
            profile = await self._profile(session, chat_id)
            source = await session.get(FeedbackSubscriptionRow, chat_id)
            if not profile or not source or source.account_id != profile.drova_user_id:
                return FeedbackSettings(kind=kind)
            row = await self._destination(session, chat_id, kind)
            example = source.example_text if kind == "personal" else source.channel_example_text
            if row is None:
                return FeedbackSettings(example_text=example, kind=kind)
            return FeedbackSettings(
                row.enabled,
                row.initialized,
                row.generation,
                source.suspended or row.suspended,
                example,
                row.id,
                row.target_chat_id,
                row.title,
                kind,
            )

    async def set_enabled(
        self,
        chat_id: int,
        enabled: bool,
        kind: RecipientKind = "personal",
        *,
        revision: str | None = None,
    ) -> FeedbackSettings:
        async with chat_lock(chat_id), self._write_lock, self.session_factory.begin() as session:
            profile = await self._profile(session, chat_id)
            if profile is None:
                return FeedbackSettings(kind=kind)
            source = await self._source(session, profile)
            row = await self._destination(session, chat_id, kind)
            if row is None:
                if kind == "channel":
                    raise StaleFeedbackContext()
                row = FeedbackDestinationRow(
                    chat_id=chat_id,
                    account_id=source.account_id,
                    kind=kind,
                    target_chat_id=chat_id,
                    enabled=False,
                    initialized=False,
                    generation=0,
                )
                session.add(row)
                await session.flush()
            if revision is not None and revision != f"{row.id}-{row.generation}":
                raise StaleFeedbackContext()
            if row.enabled != enabled or (enabled and (row.suspended or source.suspended)):
                row.enabled, row.initialized, row.suspended = enabled, False, None
                row.generation += 1
                if enabled:
                    source.suspended = None
                await self._cancel_parts(session, row.id)
        return await self.settings(chat_id, kind)

    @staticmethod
    async def _cancel_parts(session: AsyncSession, destination_id: int) -> None:
        await session.execute(
            delete(FeedbackPartRow).where(
                FeedbackPartRow.destination_id == destination_id,
                FeedbackPartRow.status == "pending",
            )
        )

    async def eligible_chats(self) -> list[int]:
        async with self.session_factory() as session:
            return list(
                await session.scalars(
                    select(FeedbackSubscriptionRow.chat_id)
                    .distinct()
                    .join(
                        ChatProfileRow,
                        ChatProfileRow.telegram_chat_id == FeedbackSubscriptionRow.chat_id,
                    )
                    .join(
                        FeedbackDestinationRow,
                        FeedbackDestinationRow.chat_id == FeedbackSubscriptionRow.chat_id,
                    )
                    .where(
                        FeedbackSubscriptionRow.suspended.is_(None),
                        FeedbackDestinationRow.enabled.is_(True),
                        FeedbackDestinationRow.suspended.is_(None),
                        FeedbackDestinationRow.account_id == FeedbackSubscriptionRow.account_id,
                        ChatProfileRow.drova_user_id == FeedbackSubscriptionRow.account_id,
                        ChatProfileRow.encrypted_proxy_token.is_not(None),
                    )
                )
            )

    @staticmethod
    async def _active_destinations(
        session: AsyncSession, chat_id: int, account_id: str
    ) -> list[FeedbackDestinationRow]:
        return list(
            await session.scalars(
                select(FeedbackDestinationRow).where(
                    FeedbackDestinationRow.chat_id == chat_id,
                    FeedbackDestinationRow.account_id == account_id,
                    FeedbackDestinationRow.enabled.is_(True),
                    FeedbackDestinationRow.suspended.is_(None),
                )
            )
        )

    async def begin_poll(self, chat_id: int, now: datetime) -> PollContext | None:
        async with chat_lock(chat_id), self._write_lock, self.session_factory.begin() as session:
            source = await session.get(FeedbackSubscriptionRow, chat_id)
            profile = await self._profile(session, chat_id)
            if not source or not profile or source.suspended:
                return None
            if profile.drova_user_id != source.account_id:
                return None
            destinations = await self._active_destinations(session, chat_id, source.account_id)
            if not destinations:
                return None
            if source.last_poll_at is not None and now.timestamp() - source.last_poll_at < 60:
                return None
            source.last_poll_at = now.timestamp()
            return PollContext(
                chat_id,
                source.account_id,
                source.generation,
                profile.encrypted_proxy_token or b"",
                profile.timezone,
                {row.id: row.generation for row in destinations},
            )

    @staticmethod
    async def _current(session: AsyncSession, ctx: PollContext) -> FeedbackSubscriptionRow | None:
        source = await session.get(FeedbackSubscriptionRow, ctx.chat_id)
        profile = await FeedbackStore._profile(session, ctx.chat_id)
        if not (
            source
            and profile
            and not source.suspended
            and source.account_id == ctx.account_id
            and source.generation == ctx.generation
            and profile.drova_user_id == ctx.account_id
            and profile.encrypted_proxy_token == ctx.encrypted_token
        ):
            return None
        destinations = await FeedbackStore._active_destinations(
            session, ctx.chat_id, ctx.account_id
        )
        return (
            source
            if any(ctx.destinations.get(r.id) == r.generation for r in destinations)
            else None
        )

    async def persist_token(self, ctx: PollContext, token: str) -> None:
        async with (
            chat_lock(ctx.chat_id),
            self._write_lock,
            self.session_factory.begin() as session,
        ):
            if await self._current(session, ctx) is None:
                raise StaleFeedbackContext()
            encrypted = self.encryptor.encrypt(token)
            await session.execute(
                update(ChatProfileRow)
                .where(
                    ChatProfileRow.telegram_chat_id == ctx.chat_id,
                    ChatProfileRow.drova_user_id == ctx.account_id,
                    ChatProfileRow.encrypted_proxy_token == ctx.encrypted_token,
                )
                .values(encrypted_proxy_token=encrypted)
            )
        ctx.encrypted_token = encrypted

    async def names(self, chat_id: int) -> tuple[dict[str, str], dict[str, str]]:
        async with self.session_factory() as session:
            return (
                await StationCacheRepository(session).station_names(chat_id),
                await ProductCacheRepository(session).title_map(),
            )

    async def cache_names(
        self, ctx: PollContext, stations: Sequence[Station], products: Sequence[CatalogProduct]
    ) -> None:
        async with (
            chat_lock(ctx.chat_id),
            self._write_lock,
            self.session_factory.begin() as session,
        ):
            if await self._current(session, ctx) is None:
                return
            if stations:
                await StationCacheRepository(session).replace_for_chat(ctx.chat_id, stations)
            if products:
                await ProductCacheRepository(session).upsert_catalog(products)

    async def ingest(
        self,
        ctx: PollContext,
        messages: Mapping[str, list[str]],
        example_text: str | None,
        now: datetime,
        *,
        channel_messages: Mapping[str, list[str]] | None = None,
        channel_example: str | None = None,
    ) -> int:
        async with (
            chat_lock(ctx.chat_id),
            self._write_lock,
            self.session_factory.begin() as session,
        ):
            source = await self._current(session, ctx)
            if source is None:
                return 0
            count = 0
            for row in await self._active_destinations(session, ctx.chat_id, ctx.account_id):
                if ctx.destinations.get(row.id) != row.generation:
                    continue
                payload = messages if row.kind == "personal" else (channel_messages or {})
                seen = set(
                    await session.scalars(
                        select(FeedbackSeenRow.session_id).where(
                            FeedbackSeenRow.destination_id == row.id,
                            FeedbackSeenRow.account_id == ctx.account_id,
                        )
                    )
                )
                for session_id, parts in payload.items():
                    if session_id in seen:
                        continue
                    session.add(
                        FeedbackSeenRow(
                            destination_id=row.id,
                            chat_id=ctx.chat_id,
                            account_id=ctx.account_id,
                            session_id=session_id,
                        )
                    )
                    if not row.initialized:
                        continue
                    count += 1
                    for index, text in enumerate(parts):
                        session.add(
                            FeedbackPartRow(
                                destination_id=row.id,
                                chat_id=ctx.chat_id,
                                account_id=ctx.account_id,
                                session_id=session_id,
                                part_number=index,
                                text=text,
                                status="pending",
                                attempts=0,
                                next_attempt_at=now.timestamp(),
                            )
                        )
                row.initialized = True
            source.last_success_at = now.timestamp()
            if example_text is not None:
                source.example_text = example_text
            if channel_example is not None:
                source.channel_example_text = channel_example
            return count

    async def pending(self, chat_id: int, kind: RecipientKind = "personal") -> list[DeliveryPart]:
        async with self.session_factory() as session:
            source = await session.get(FeedbackSubscriptionRow, chat_id)
            profile = await self._profile(session, chat_id)
            row = await self._destination(session, chat_id, kind)
            if (
                not source
                or not profile
                or not row
                or not row.enabled
                or row.suspended
                or source.suspended
                or profile.drova_user_id != source.account_id
                or row.account_id != source.account_id
            ):
                return []
            parts = await session.scalars(
                select(FeedbackPartRow)
                .where(
                    FeedbackPartRow.destination_id == row.id,
                    FeedbackPartRow.account_id == source.account_id,
                    FeedbackPartRow.status == "pending",
                )
                .order_by(FeedbackPartRow.id)
            )
            return [
                DeliveryPart(
                    p.id,
                    p.text,
                    p.next_attempt_at,
                    p.attempts,
                    row.id,
                    row.target_chat_id,
                    row.generation,
                    kind,
                )
                for p in parts
            ]

    async def complete(self, part_id: int) -> None:
        async with self._write_lock, self.session_factory.begin() as session:
            await session.execute(
                update(FeedbackPartRow).where(FeedbackPartRow.id == part_id).values(status="sent")
            )

    async def retry(self, part_id: int, now: datetime, delay: float) -> None:
        async with self._write_lock, self.session_factory.begin() as session:
            await session.execute(
                update(FeedbackPartRow)
                .where(FeedbackPartRow.id == part_id)
                .values(
                    attempts=FeedbackPartRow.attempts + 1, next_attempt_at=now.timestamp() + delay
                )
            )

    async def suspend(
        self,
        chat_id: int,
        reason: str,
        ctx: PollContext | None = None,
        *,
        kind: RecipientKind = "personal",
    ) -> None:
        # Caller holds the owner lock during scanning/delivery.
        async with self._write_lock, self.session_factory.begin() as session:
            source = await session.get(FeedbackSubscriptionRow, chat_id)
            if ctx is not None and await self._current(session, ctx) is None:
                return
            if reason == "auth":
                if source:
                    source.suspended = reason
                    source.generation += 1
            else:
                row = await self._destination(session, chat_id, kind)
                if row:
                    row.suspended = reason
                    row.generation += 1
                    if kind == "channel":
                        await self._cancel_parts(session, row.id)

    async def suspend_channel_target(
        self,
        target_chat_id: int,
        *,
        owner_chat_id: int | None = None,
        revision: str | None = None,
    ) -> None:
        async with self.session_factory() as session:
            owner = await session.scalar(
                select(FeedbackDestinationRow.chat_id).where(
                    FeedbackDestinationRow.kind == "channel",
                    FeedbackDestinationRow.target_chat_id == target_chat_id,
                )
            )
        if owner is None or (owner_chat_id is not None and owner_chat_id != owner):
            return
        async with chat_lock(owner), self._write_lock, self.session_factory.begin() as session:
            row = await self._destination(session, owner, "channel")
            if (
                row
                and row.target_chat_id == target_chat_id
                and (revision is None or revision == f"{row.id}-{row.generation}")
            ):
                row.suspended = "permissions"
                row.generation += 1
                await self._cancel_parts(session, row.id)

    @staticmethod
    async def _draft(
        session: AsyncSession, chat_id: int, user_id: int, now: datetime
    ) -> FeedbackWizardRow | None:
        profile = await FeedbackStore._profile(session, chat_id)
        row = await session.get(FeedbackWizardRow, chat_id)
        if (
            row
            and profile
            and chat_id == user_id == row.user_id
            and row.expires_at > now.timestamp()
            and row.account_id == profile.drova_user_id
        ):
            return row
        return None

    async def wizard(self, chat_id: int, user_id: int, now: datetime) -> ChannelDraft | None:
        async with self.session_factory() as session:
            row = await self._draft(session, chat_id, user_id, now)
            if row is None:
                return None
            return ChannelDraft(
                row.nonce,
                row.request_id,
                row.account_id,
                row.candidate_id,
                row.candidate_title,
                row.binding_generation,
                row.binding_id,
            )

    async def has_wizard(self, chat_id: int, user_id: int) -> bool:
        """Allow cancelling an expired reply keyboard without consuming ordinary text."""
        async with self.session_factory() as session:
            row = await session.get(FeedbackWizardRow, chat_id)
            return bool(row and row.user_id == user_id == chat_id)

    async def begin_wizard(self, chat_id: int, user_id: int, now: datetime) -> ChannelDraft:
        async with chat_lock(chat_id), self._write_lock, self.session_factory.begin() as session:
            profile = await self._profile(session, chat_id)
            if not profile or chat_id != user_id or chat_id <= 0:
                raise StaleFeedbackContext()
            await self._source(session, profile)
            binding = await self._destination(session, chat_id, "channel")
            await session.execute(
                delete(FeedbackWizardRow).where(FeedbackWizardRow.chat_id == chat_id)
            )
            nonce, request_id = secrets.token_hex(8), secrets.randbelow(2**31)
            session.add(
                FeedbackWizardRow(
                    chat_id=chat_id,
                    user_id=user_id,
                    account_id=profile.drova_user_id or "",
                    nonce=nonce,
                    request_id=request_id,
                    expires_at=now.timestamp() + 900,
                    binding_generation=binding.generation if binding else None,
                    binding_id=binding.id if binding else None,
                )
            )
            return ChannelDraft(
                nonce,
                request_id,
                profile.drova_user_id or "",
                None,
                None,
                binding.generation if binding else None,
                binding.id if binding else None,
            )

    async def select_candidate(
        self, chat_id: int, user_id: int, nonce: str, channel_id: int, title: str, now: datetime
    ) -> str:
        async with chat_lock(chat_id), self._write_lock, self.session_factory.begin() as session:
            row = await self._draft(session, chat_id, user_id, now)
            if row is None or row.nonce != nonce:
                raise StaleFeedbackContext()
            row.candidate_id, row.candidate_title = channel_id, title[:255]
            # Every preview approves one exact candidate, including overlapping selections.
            row.nonce = secrets.token_hex(8)
            return row.nonce

    async def confirm_candidate(
        self, chat_id: int, user_id: int, nonce: str, channel_id: int, title: str, now: datetime
    ) -> None:
        async with chat_lock(chat_id), self._write_lock, self.session_factory.begin() as session:
            draft = await self._draft(session, chat_id, user_id, now)
            row = await self._destination(session, chat_id, "channel")
            if (
                draft is None
                or draft.nonce != nonce
                or draft.candidate_id != channel_id
                or draft.binding_id != (row.id if row else None)
                or draft.binding_generation != (row.generation if row else None)
            ):
                raise StaleFeedbackContext()
            bound = await session.scalar(
                select(FeedbackDestinationRow).where(
                    FeedbackDestinationRow.target_chat_id == channel_id,
                )
            )
            if bound is not None and bound.chat_id != chat_id:
                raise ChannelAlreadyBound()
            if row is None:
                row = FeedbackDestinationRow(
                    chat_id=chat_id,
                    account_id=draft.account_id,
                    kind="channel",
                    target_chat_id=channel_id,
                    title=title[:255],
                    enabled=True,
                    initialized=False,
                    generation=0,
                )
                session.add(row)
            elif row.target_chat_id != channel_id:
                for table in (FeedbackPartRow, FeedbackSeenRow):
                    await session.execute(delete(table).where(table.destination_id == row.id))
                row.target_chat_id, row.title = channel_id, title[:255]
                row.enabled, row.initialized, row.suspended = True, False, None
                row.generation += 1
            elif not row.enabled or row.suspended:
                row.enabled, row.initialized, row.suspended = True, False, None
                row.generation += 1
                await self._cancel_parts(session, row.id)
            source = await session.get(FeedbackSubscriptionRow, chat_id)
            if source:
                source.suspended = None
            await session.delete(draft)

    async def cancel_wizard(self, chat_id: int, user_id: int, nonce: str | None = None) -> None:
        if chat_id != user_id:
            raise StaleFeedbackContext()
        async with chat_lock(chat_id), self._write_lock, self.session_factory.begin() as session:
            row = await session.get(FeedbackWizardRow, chat_id)
            if nonce is not None and (row is None or row.nonce != nonce):
                raise StaleFeedbackContext()
            await session.execute(
                delete(FeedbackWizardRow).where(FeedbackWizardRow.chat_id == chat_id)
            )

    async def disconnect_channel(self, chat_id: int, revision: str | None = None) -> None:
        async with chat_lock(chat_id), self._write_lock, self.session_factory.begin() as session:
            row = await self._destination(session, chat_id, "channel")
            if revision is not None and (not row or revision != f"{row.id}-{row.generation}"):
                raise StaleFeedbackContext()
            if row:
                for table in (FeedbackPartRow, FeedbackSeenRow):
                    await session.execute(delete(table).where(table.destination_id == row.id))
                await session.delete(row)
            await session.execute(
                delete(FeedbackWizardRow).where(FeedbackWizardRow.chat_id == chat_id)
            )
