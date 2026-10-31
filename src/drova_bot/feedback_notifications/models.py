"""Small feedback DTOs; no raw API payloads are persisted."""

from dataclasses import dataclass, field
from typing import Literal

RecipientKind = Literal["personal", "channel"]


class StaleFeedbackContext(Exception):
    """A scan or setup no longer belongs to the active account/settings."""


class ChannelAlreadyBound(Exception):
    """The target channel belongs to another merchant profile."""


@dataclass(frozen=True, slots=True)
class FeedbackSettings:
    enabled: bool = False
    initialized: bool = False
    generation: int = 0
    suspended: str | None = None
    example_text: str | None = None
    destination_id: int | None = None
    target_chat_id: int | None = None
    title: str | None = None
    kind: RecipientKind = "personal"


@dataclass(slots=True)
class PollContext:
    chat_id: int
    account_id: str
    generation: int
    encrypted_token: bytes
    timezone: str
    destinations: dict[int, int] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class ChannelDraft:
    nonce: str
    request_id: int
    account_id: str
    candidate_id: int | None
    candidate_title: str | None
    binding_generation: int | None
    binding_id: int | None


@dataclass(frozen=True, slots=True)
class ClientUsage:
    total_seconds: int
    station_seconds: int
    incomplete: bool


@dataclass(frozen=True, slots=True)
class DeliveryPart:
    id: int
    text: str
    next_attempt_at: float
    attempts: int
    destination_id: int
    target_chat_id: int
    generation: int
    kind: RecipientKind


def has_feedback(score: int | None, comment: str | None) -> bool:
    return (type(score) is int and 1 <= score <= 5) or bool(comment and comment.strip())
