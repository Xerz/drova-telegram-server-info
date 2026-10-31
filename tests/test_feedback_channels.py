from __future__ import annotations

import json
from dataclasses import replace
from datetime import timedelta
from pathlib import Path

import pytest
from aiogram.exceptions import TelegramForbiddenError
from aiogram.methods import SendMessage

from drova_bot.feedback_notifications.channels import ChannelAccessDenied, ChannelInfo
from drova_bot.feedback_notifications.models import RecipientKind
from drova_bot.feedback_notifications.renderers import render_notification
from drova_bot.feedback_notifications.service import FeedbackService
from drova_bot.feedback_notifications.storage import FeedbackStore
from drova_bot.feedback_notifications.worker import FeedbackWorker
from tests.test_feedback_notifications import (
    DATA,
    NOW,
    SESSIONS,
    Client,
    Factory,
    Sender,
)

FIXTURE = json.loads(
    (Path(__file__).parents[1] / "specs/v2/fixtures/ui/feedback-channel.json").read_text()
)
CHANNEL = FIXTURE["channel"]["id"]


class Gateway:
    def __init__(self) -> None:
        self.failure: Exception | None = None
        self.calls: list[tuple[int, int]] = []

    async def validate(self, channel_id: int, user_id: int) -> ChannelInfo:
        self.calls.append((channel_id, user_id))
        if self.failure:
            raise self.failure
        return ChannelInfo(channel_id, FIXTURE["channel"]["title"])


async def bind(store: FeedbackStore, channel: int = CHANNEL) -> FeedbackService:
    service = FeedbackService(store, Gateway(), clock=lambda: NOW)
    prompt = await service.begin_channel(101, 101)
    assert prompt.request_id is not None
    preview = await service.select_channel(101, 101, channel, request_id=prompt.request_id)
    assert preview.rendered.keyboard is not None
    callback = preview.rendered.keyboard.rows[0][0].callback_data
    from drova_bot.telegram.callbacks import parse_callback_data

    nonce = parse_callback_data(callback).draft_id
    assert nonce
    await service.confirm_channel(101, 101, nonce)
    return service


def test_compact_channel_and_personal_rendering() -> None:
    variants: list[tuple[RecipientKind, str]] = [("personal", "ваши"), ("channel", "наши")]
    for kind, pronoun in variants:
        text = render_notification(
            SESSIONS[0],
            SESSIONS,
            DATA["stations"],
            DATA["products"],
            now=NOW,
            timezone=DATA["timezone"],
            recipient=kind,
        )[0]
        assert f"Все {pronoun} станции" in text
        assert FIXTURE["compact_lines"] in text
        assert "завершена" not in text and "прервана" not in text
        assert f'href="https://drova.io/stations/{SESSIONS[0].server_id}"' in text
        assert "<b><a href=" in text
        assert "\n\n⭐⭐" not in text and "☆☆\n\n" not in text


@pytest.mark.asyncio
async def test_native_wizard_auth_identity_expiry_replay_and_binding(store: FeedbackStore) -> None:
    gateway = Gateway()
    now = NOW
    service = FeedbackService(store, gateway, clock=lambda: now)
    assert "/token" in (await service.begin_channel(999, 999)).rendered.text
    assert (await service.begin_channel(101, 202)).request_id is None
    prompt = await service.begin_channel(101, 101)
    assert prompt.request_id is not None
    bad = await service.select_channel(101, 101, CHANNEL, request_id=prompt.request_id + 1)
    assert "устарел" in bad.rendered.text
    preview = await service.select_channel(101, 101, CHANNEL, request_id=prompt.request_id)
    assert "Отзывы &lt;А&gt; &amp; игры" in preview.rendered.text
    assert "Все наши станции" in preview.rendered.text
    draft = await store.wizard(101, 101, now)
    assert draft is not None
    assert "личном чате" in (await service.confirm_channel(101, 202, draft.nonce)).rendered.text
    gateway.failure = ChannelAccessDenied()
    assert "прав" in (await service.confirm_channel(101, 101, draft.nonce)).rendered.text
    assert (await store.settings(101, "channel")).target_chat_id is None
    gateway.failure = None
    now += timedelta(minutes=16)
    assert "устарел" in (await service.confirm_channel(101, 101, draft.nonce)).rendered.text
    await bind(store)
    assert (await store.settings(101, "channel")).enabled
    assert not (await store.settings(101)).enabled
    assert "устарел" in (await service.confirm_channel(101, 101, draft.nonce)).rendered.text
    assert len(gateway.calls) >= 2


@pytest.mark.asyncio
async def test_cancel_replacement_and_unique_channel(store: FeedbackStore) -> None:
    service = await bind(store)
    first = await store.settings(101, "channel")
    prompt = await service.begin_channel(101, 101)
    await service.select_channel(101, 101, CHANNEL - 1, request_id=prompt.request_id)
    await service.cancel_channel(101, 101)
    assert (await store.settings(101, "channel")).target_chat_id == CHANNEL
    other = FeedbackService(store, Gateway(), clock=lambda: NOW)
    p = await other.begin_channel(202, 202)
    await other.select_channel(202, 202, CHANNEL, request_id=p.request_id)
    draft = await store.wizard(202, 202, NOW)
    assert draft
    assert "уже подключён" in (await other.confirm_channel(202, 202, draft.nonce)).rendered.text
    assert (await store.settings(101, "channel")).generation == first.generation
    await service.disconnect_channel(101, 101)
    assert (await store.settings(101, "channel")).target_chat_id is None


@pytest.mark.asyncio
async def test_shared_scan_channel_only_baseline_and_independent_personal_enable(
    store: FeedbackStore,
) -> None:
    await bind(store)
    client, sender, gateway = Client(), Sender(), Gateway()
    now = NOW
    worker = FeedbackWorker(
        store, Factory(client), sender, channel_gateway=gateway, clock=lambda: now
    )
    client.rows = []
    await worker.scan(101)
    await store.set_enabled(101, True)
    now += timedelta(seconds=60)
    client.rows = SESSIONS
    await worker.scan(101)
    await worker.deliver(101)
    assert len(client.calls) == 2
    assert len(sender.sent) == 2 and all(chat == CHANNEL for chat, _ in sender.sent)
    assert all("Все наши станции" in text for _, text in sender.sent)
    assert not await store.pending(101)
    assert (await store.settings(101)).initialized
    assert (await store.settings(101, "channel")).initialized
    now += timedelta(seconds=60)
    client.rows = [replace(SESSIONS[0], uuid="fresh")]
    await worker.scan(101)
    await worker.deliver(101)
    assert {chat for chat, _ in sender.sent[-2:]} == {101, CHANNEL}


@pytest.mark.asyncio
async def test_channel_failure_does_not_suspend_personal_and_membership_loss_cancels(
    store: FeedbackStore,
) -> None:
    await bind(store)
    await store.set_enabled(101, True)
    client, sender, gateway = Client(), Sender(), Gateway()
    now = NOW
    worker = FeedbackWorker(
        store, Factory(client), sender, channel_gateway=gateway, clock=lambda: now
    )
    client.rows = []
    await worker.scan(101)
    now += timedelta(seconds=60)
    client.rows = SESSIONS
    await worker.scan(101)
    gateway.failure = ChannelAccessDenied()
    await worker.deliver(101)
    assert len(sender.sent) == 2 and all(chat == 101 for chat, _ in sender.sent)
    assert (await store.settings(101, "channel")).suspended == "permissions"
    assert not (await store.settings(101)).suspended
    assert not await store.pending(101, "channel")
    await store.suspend_channel_target(CHANNEL)
    assert (await store.settings(101, "channel")).suspended == "permissions"


@pytest.mark.asyncio
async def test_private_block_does_not_stop_channel(store: FeedbackStore) -> None:
    await bind(store)
    await store.set_enabled(101, True)

    class SelectiveSender(Sender):
        async def send(self, chat: int, text: str) -> None:
            if chat == 101:
                raise TelegramForbiddenError(
                    method=SendMessage(chat_id=chat, text=text), message="x"
                )
            await super().send(chat, text)

    client, sender = Client(), SelectiveSender()
    now = NOW
    worker = FeedbackWorker(
        store, Factory(client), sender, channel_gateway=Gateway(), clock=lambda: now
    )
    client.rows = []
    await worker.scan(101)
    now += timedelta(seconds=60)
    client.rows = SESSIONS
    await worker.scan(101)
    await worker.deliver(101)
    assert (await store.settings(101)).suspended == "telegram"
    assert not (await store.settings(101, "channel")).suspended
    assert len(sender.sent) == 2
    assert 101 in await store.eligible_chats()


@pytest.mark.asyncio
async def test_channel_off_and_new_binding_ignore_inflight_results(store: FeedbackStore) -> None:
    await bind(store)
    await store.set_enabled(101, True)
    ctx = await store.begin_poll(101, NOW)
    assert ctx
    await store.set_enabled(101, False, "channel")
    await store.ingest(ctx, {"old": ["private"]}, None, NOW, channel_messages={"old": ["public"]})
    assert (await store.settings(101)).initialized
    assert not (await store.settings(101, "channel")).initialized
    assert not await store.pending(101, "channel")
    assert await store.begin_poll(101, NOW + timedelta(seconds=59)) is None
    reopened = FeedbackStore(store.session_factory, store.encryptor)
    assert not (await reopened.settings(101, "channel")).enabled
    assert (await reopened.settings(101)).initialized


@pytest.mark.asyncio
async def test_same_account_token_logout_and_switch_preserve_or_clear_channel_state(
    store: FeedbackStore,
) -> None:
    from drova_bot.storage.repositories import ChatProfileRepository

    service = await bind(store)
    client = Client()
    client.rows = []
    now = NOW
    worker = FeedbackWorker(
        store, Factory(client), Sender(), channel_gateway=Gateway(), clock=lambda: now
    )
    await worker.scan(101)
    now += timedelta(seconds=60)
    client.rows = SESSIONS
    await worker.scan(101)
    original = await store.settings(101, "channel")
    jobs = await store.pending(101, "channel")
    await service.begin_channel(101, 101)
    ctx = await store.begin_poll(101, now + timedelta(seconds=60))
    assert ctx
    async with store.session_factory.begin() as db:
        await ChatProfileRepository(db, store.encryptor).connect_token(
            101, drova_user_id="owner-1", proxy_token="replacement"
        )
    current = await store.settings(101, "channel")
    assert current.initialized and current.enabled
    assert current.target_chat_id == original.target_chat_id
    assert [j.text for j in await store.pending(101, "channel")] == [j.text for j in jobs]
    from drova_bot.feedback_notifications.models import StaleFeedbackContext

    with pytest.raises(StaleFeedbackContext):
        await store.persist_token(ctx, "stale")
    assert await store.ingest(ctx, {}, None, now) == 0
    reopened = FeedbackStore(store.session_factory, store.encryptor)
    assert (await reopened.settings(101, "channel")).initialized
    async with store.session_factory.begin() as db:
        await ChatProfileRepository(db, store.encryptor).connect_token(
            101, drova_user_id="owner-2", proxy_token="other-account"
        )
    assert (await store.settings(101, "channel")).target_chat_id is None
    assert not await store.pending(101, "channel")
    assert await store.wizard(101, 101, NOW) is None
    await bind(store)
    async with store.session_factory.begin() as db:
        await ChatProfileRepository(db, store.encryptor).logout(101)
    assert not await store.eligible_chats()
    assert (await store.settings(101, "channel")).target_chat_id is None
    assert await store.wizard(101, 101, NOW) is None


@pytest.mark.asyncio
async def test_reenable_and_replacement_silence_only_channel_and_cancel_old_queue(
    store: FeedbackStore,
) -> None:
    service = await bind(store)
    await store.set_enabled(101, True)
    now = NOW
    client, sender = Client(), Sender()
    client.rows = []
    worker = FeedbackWorker(
        store, Factory(client), sender, channel_gateway=Gateway(), clock=lambda: now
    )
    await worker.scan(101)
    await store.set_enabled(101, False, "channel")
    await store.set_enabled(101, True, "channel")
    now += timedelta(seconds=60)
    client.rows = SESSIONS
    await worker.scan(101)
    assert len(await store.pending(101)) == 2
    assert not await store.pending(101, "channel")
    now += timedelta(seconds=60)
    client.rows = [replace(SESSIONS[0], uuid="new-review")]
    await worker.scan(101)
    assert len(await store.pending(101, "channel")) == 1
    prompt = await service.begin_channel(101, 101)
    await service.select_channel(101, 101, CHANNEL - 1, request_id=prompt.request_id)
    draft = await store.wizard(101, 101, NOW)
    assert draft
    await service.confirm_channel(101, 101, draft.nonce)
    assert (await store.settings(101, "channel")).target_chat_id == CHANNEL - 1
    assert not await store.pending(101, "channel")
    assert (await store.settings(101)).initialized
    assert len(await store.pending(101)) == 3
    now += timedelta(seconds=60)
    client.rows = [replace(SESSIONS[0], uuid="during-replacement")]
    await worker.scan(101)
    assert not await store.pending(101, "channel")
    assert len(await store.pending(101)) == 4


@pytest.mark.asyncio
async def test_channel_retry_restart_and_parts_do_not_block_personal(store: FeedbackStore) -> None:
    from aiogram.exceptions import TelegramRetryAfter

    await bind(store)
    await store.set_enabled(101, True)
    client = Client()
    client.rows = []
    now = NOW

    class LimitedSender(Sender):
        limited = True

        async def send(self, chat: int, text: str) -> None:
            if chat == CHANNEL and self.limited:
                raise TelegramRetryAfter(
                    method=SendMessage(chat_id=chat, text=text), message="x", retry_after=120
                )
            await super().send(chat, text)

    sender = LimitedSender()
    worker = FeedbackWorker(
        store, Factory(client), sender, channel_gateway=Gateway(), clock=lambda: now
    )
    await worker.scan(101)
    now += timedelta(seconds=60)
    client.rows = [replace(SESSIONS[0], score_text="<>&😀\n" * 2000)]
    await worker.scan(101)
    channel_jobs = await store.pending(101, "channel")
    assert len(channel_jobs) > 1
    # A completed first part survives restart and is never sent again.
    await store.complete(channel_jobs[0].id)
    await worker.deliver(101)
    assert all(chat == 101 for chat, _ in sender.sent)
    assert (await store.pending(101, "channel"))[0].next_attempt_at == now.timestamp() + 120
    reopened = FeedbackStore(store.session_factory, store.encryptor)
    worker = FeedbackWorker(
        reopened, Factory(client), sender, channel_gateway=Gateway(), clock=lambda: now
    )
    sender.limited = False
    await worker.deliver(101)
    assert all(chat == 101 for chat, _ in sender.sent)
    now += timedelta(seconds=120)
    await worker.deliver(101)
    public = [text for chat, text in sender.sent if chat == CHANNEL]
    assert public == [job.text for job in channel_jobs[1:]]
    assert not await reopened.pending(101, "channel")


@pytest.mark.asyncio
async def test_native_confirmation_race_with_logout_and_new_wizard(store: FeedbackStore) -> None:
    import asyncio

    from drova_bot.storage.repositories import ChatProfileRepository

    gateway = Gateway()
    service = FeedbackService(store, gateway, clock=lambda: NOW)
    prompt = await service.begin_channel(101, 101)
    await service.select_channel(101, 101, CHANNEL, request_id=prompt.request_id)
    draft = await store.wizard(101, 101, NOW)
    assert draft
    entered, release = asyncio.Event(), asyncio.Event()

    class BlockedGateway(Gateway):
        async def validate(self, channel_id: int, user_id: int) -> ChannelInfo:
            entered.set()
            await release.wait()
            return await super().validate(channel_id, user_id)

    service.channel_gateway = BlockedGateway()
    task = asyncio.create_task(service.confirm_channel(101, 101, draft.nonce))
    await entered.wait()
    async with store.session_factory.begin() as db:
        await ChatProfileRepository(db, store.encryptor).logout(101)
    release.set()
    result = await task
    assert "устарел" in result.rendered.text
    assert (await store.settings(101, "channel")).target_chat_id is None


@pytest.mark.asyncio
async def test_old_candidate_preview_cannot_confirm_a_new_selection(store: FeedbackStore) -> None:
    service = FeedbackService(store, Gateway(), clock=lambda: NOW)
    prompt = await service.begin_channel(101, 101)
    await service.select_channel(101, 101, CHANNEL, request_id=prompt.request_id)
    old = await store.wizard(101, 101, NOW)
    assert old
    await service.select_channel(101, 101, CHANNEL - 1, request_id=prompt.request_id)
    new = await store.wizard(101, 101, NOW)
    assert new and new.nonce != old.nonce
    assert "устарел" in (await service.confirm_channel(101, 101, old.nonce)).rendered.text
    assert (await store.settings(101, "channel")).target_chat_id is None
    await service.confirm_channel(101, 101, new.nonce)
    assert (await store.settings(101, "channel")).target_chat_id == CHANNEL - 1


@pytest.mark.asyncio
async def test_stale_enable_permission_failure_does_not_suspend_new_channel_owner(
    store: FeedbackStore,
) -> None:
    import asyncio

    service = await bind(store)
    state = await store.settings(101, "channel")
    entered, release = asyncio.Event(), asyncio.Event()

    class LateFailure(Gateway):
        async def validate(self, channel_id: int, user_id: int) -> ChannelInfo:
            entered.set()
            await release.wait()
            raise ChannelAccessDenied()

    service.channel_gateway = LateFailure()
    task = asyncio.create_task(
        service.set_channel_enabled(101, 101, True, f"{state.destination_id}-{state.generation}")
    )
    await entered.wait()
    await service.disconnect_channel(101, 101)
    other = FeedbackService(store, Gateway(), clock=lambda: NOW)
    prompt = await other.begin_channel(202, 202)
    await other.select_channel(202, 202, CHANNEL, request_id=prompt.request_id)
    draft = await store.wizard(202, 202, NOW)
    assert draft
    await other.confirm_channel(202, 202, draft.nonce)
    release.set()
    await task
    assert not (await store.settings(202, "channel")).suspended


@pytest.mark.asyncio
async def test_telegram_bad_request_for_lost_write_access_suspends_channel(
    store: FeedbackStore,
) -> None:
    from aiogram.exceptions import TelegramBadRequest

    await bind(store)
    now = NOW
    client, sender = Client(), Sender()
    client.rows = []
    worker = FeedbackWorker(
        store, Factory(client), sender, channel_gateway=Gateway(), clock=lambda: now
    )
    await worker.scan(101)
    now += timedelta(seconds=60)
    client.rows = SESSIONS
    await worker.scan(101)
    sender.failure = TelegramBadRequest(
        method=SendMessage(chat_id=CHANNEL, text="x"),
        message="not enough rights to send text messages",
    )
    await worker.deliver(101)
    assert (await store.settings(101, "channel")).suspended == "permissions"
    assert not await store.pending(101, "channel")


@pytest.mark.asyncio
async def test_off_without_network_and_cancel_background_channel_delivery(
    store: FeedbackStore,
) -> None:
    import asyncio

    from drova_bot.storage.locks import chat_lock

    service = await bind(store)
    state = await store.settings(101, "channel")
    assert isinstance(service.channel_gateway, Gateway)
    service.channel_gateway.failure = RuntimeError("network must not be called")
    await service.set_channel_enabled(101, 101, False, f"{state.destination_id}-{state.generation}")
    assert not (await store.settings(101, "channel")).enabled
    await store.set_enabled(101, True, "channel")
    client = Client()
    client.rows = []
    now = NOW
    entered = asyncio.Event()

    class BlockingGateway(Gateway):
        async def validate(self, channel_id: int, user_id: int) -> ChannelInfo:
            entered.set()
            await asyncio.Event().wait()
            return await super().validate(channel_id, user_id)

    worker = FeedbackWorker(
        store, Factory(client), Sender(), channel_gateway=BlockingGateway(), clock=lambda: now
    )
    await worker.scan(101)
    now += timedelta(seconds=60)
    client.rows = SESSIONS
    await worker.scan(101)
    task = asyncio.create_task(worker._run_chat(101))
    worker.tasks[101] = task
    await entered.wait()
    await worker.close()
    assert task.cancelled() and not worker.tasks
    async with chat_lock(101):
        assert await store.pending(101, "channel")
