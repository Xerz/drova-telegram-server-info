"""Independent feedback destinations and private channel setup."""

import sqlalchemy as sa
from alembic import op

revision = "0005_feedback_channels"
down_revision = "0004_feedback_notifications"
branch_labels = None
depends_on = None


def upgrade() -> None:
    op.create_table(
        "feedback_destinations",
        sa.Column("id", sa.Integer(), primary_key=True, autoincrement=True),
        sa.Column("chat_id", sa.BigInteger(), nullable=False),
        sa.Column("account_id", sa.String(255), nullable=False),
        sa.Column("kind", sa.String(16), nullable=False),
        sa.Column("target_chat_id", sa.BigInteger(), nullable=False),
        sa.Column("title", sa.Text()),
        sa.Column("enabled", sa.Boolean(), nullable=False),
        sa.Column("initialized", sa.Boolean(), nullable=False),
        sa.Column("generation", sa.Integer(), nullable=False),
        sa.Column("suspended", sa.String(32)),
        sa.UniqueConstraint("chat_id", "kind", name="uq_feedback_destination_kind"),
        sa.UniqueConstraint("target_chat_id", name="uq_feedback_destination_target"),
        sqlite_autoincrement=True,
    )
    op.create_index("ix_feedback_destinations_chat_id", "feedback_destinations", ["chat_id"])
    op.execute(
        sa.text("""
        INSERT INTO feedback_destinations
          (chat_id, account_id, kind, target_chat_id, enabled, initialized, generation, suspended)
        SELECT chat_id, account_id, 'personal', chat_id, enabled, initialized, generation,
          CASE WHEN suspended = 'auth' THEN NULL ELSE suspended END
        FROM feedback_subscriptions
    """)
    )
    op.create_table(
        "feedback_seen_new",
        sa.Column("destination_id", sa.Integer(), primary_key=True),
        sa.Column("chat_id", sa.BigInteger(), nullable=False),
        sa.Column("account_id", sa.String(255), primary_key=True),
        sa.Column("session_id", sa.String(255), primary_key=True),
    )
    op.execute(
        sa.text("""
        INSERT INTO feedback_seen_new
        SELECT d.id, s.chat_id, s.account_id, s.session_id FROM feedback_seen s
        JOIN feedback_destinations d ON d.chat_id = s.chat_id
    """)
    )
    op.drop_table("feedback_seen")
    op.rename_table("feedback_seen_new", "feedback_seen")
    op.create_index("ix_feedback_seen_chat_id", "feedback_seen", ["chat_id"])
    op.create_table(
        "feedback_parts_new",
        sa.Column("id", sa.Integer(), primary_key=True, autoincrement=True),
        sa.Column("destination_id", sa.Integer(), nullable=False),
        sa.Column("chat_id", sa.BigInteger(), nullable=False),
        sa.Column("account_id", sa.String(255), nullable=False),
        sa.Column("session_id", sa.String(255), nullable=False),
        sa.Column("part_number", sa.Integer(), nullable=False),
        sa.Column("text", sa.Text(), nullable=False),
        sa.Column("status", sa.String(16), nullable=False),
        sa.Column("attempts", sa.Integer(), nullable=False),
        sa.Column("next_attempt_at", sa.Float(), nullable=False),
        sa.UniqueConstraint(
            "destination_id", "account_id", "session_id", "part_number", name="uq_feedback_part"
        ),
    )
    op.execute(
        sa.text("""
        INSERT INTO feedback_parts_new
        SELECT p.id, d.id, p.chat_id, p.account_id, p.session_id, p.part_number,
          p.text, p.status, p.attempts, p.next_attempt_at
        FROM feedback_parts p JOIN feedback_destinations d ON d.chat_id = p.chat_id
    """)
    )
    op.drop_table("feedback_parts")
    op.rename_table("feedback_parts_new", "feedback_parts")
    op.create_index("ix_feedback_parts_chat_id", "feedback_parts", ["chat_id"])
    op.create_index("ix_feedback_parts_destination_id", "feedback_parts", ["destination_id"])
    op.execute(
        sa.text("""
        UPDATE feedback_subscriptions SET suspended = NULL
        WHERE suspended IS NOT NULL AND suspended != 'auth'
    """)
    )
    # The previous preview lacks a station UUID. Only invalidate this disposable cache;
    # frozen delivery text above stays byte-for-byte intact.
    op.execute(sa.text("UPDATE feedback_subscriptions SET example_text = NULL"))
    with op.batch_alter_table("feedback_subscriptions") as batch:
        batch.drop_column("enabled")
        batch.drop_column("initialized")
        batch.add_column(sa.Column("channel_example_text", sa.Text()))
    op.create_table(
        "feedback_channel_drafts",
        sa.Column("chat_id", sa.BigInteger(), primary_key=True),
        sa.Column("user_id", sa.BigInteger(), nullable=False),
        sa.Column("account_id", sa.String(255), nullable=False),
        sa.Column("nonce", sa.String(32), nullable=False),
        sa.Column("request_id", sa.Integer(), nullable=False),
        sa.Column("expires_at", sa.Float(), nullable=False),
        sa.Column("candidate_id", sa.BigInteger()),
        sa.Column("candidate_title", sa.Text()),
        sa.Column("binding_generation", sa.Integer()),
        sa.Column("binding_id", sa.Integer()),
    )


def downgrade() -> None:
    # Channel delivery has no representation in 0004. Keep personal state/text exactly.
    op.execute(
        sa.text("""
        DELETE FROM feedback_parts WHERE destination_id IN
          (SELECT id FROM feedback_destinations WHERE kind = 'channel')
    """)
    )
    op.execute(
        sa.text("""
        DELETE FROM feedback_seen WHERE destination_id IN
          (SELECT id FROM feedback_destinations WHERE kind = 'channel')
    """)
    )
    with op.batch_alter_table("feedback_subscriptions") as batch:
        batch.add_column(sa.Column("enabled", sa.Boolean(), nullable=False, server_default="0"))
        batch.add_column(sa.Column("initialized", sa.Boolean(), nullable=False, server_default="0"))
        batch.drop_column("channel_example_text")
    op.execute(
        sa.text("""
        UPDATE feedback_subscriptions SET
          enabled = (SELECT enabled FROM feedback_destinations d
                     WHERE d.chat_id = feedback_subscriptions.chat_id AND d.kind = 'personal'),
          initialized = (SELECT initialized FROM feedback_destinations d
                     WHERE d.chat_id = feedback_subscriptions.chat_id AND d.kind = 'personal'),
          suspended = COALESCE(suspended, (SELECT suspended FROM feedback_destinations d
                     WHERE d.chat_id = feedback_subscriptions.chat_id AND d.kind = 'personal'))
        WHERE EXISTS (SELECT 1 FROM feedback_destinations d
                     WHERE d.chat_id = feedback_subscriptions.chat_id AND d.kind = 'personal')
    """)
    )
    # Rebuild original keys through Alembic's SQLite batch support.
    with op.batch_alter_table("feedback_parts") as batch:
        batch.drop_constraint("uq_feedback_part", type_="unique")
        batch.drop_index("ix_feedback_parts_destination_id")
        batch.drop_column("destination_id")
        batch.create_unique_constraint(
            "uq_feedback_part", ["chat_id", "account_id", "session_id", "part_number"]
        )
    op.create_table(
        "feedback_seen_old",
        sa.Column("chat_id", sa.BigInteger(), primary_key=True),
        sa.Column("account_id", sa.String(255), primary_key=True),
        sa.Column("session_id", sa.String(255), primary_key=True),
    )
    op.execute(
        sa.text("""
        INSERT INTO feedback_seen_old SELECT chat_id, account_id, session_id FROM feedback_seen
    """)
    )
    op.drop_table("feedback_seen")
    op.rename_table("feedback_seen_old", "feedback_seen")
    op.drop_table("feedback_channel_drafts")
    op.drop_table("feedback_destinations")
