use laravel::db::AnyTransaction;

/// Initial gateway schema. Timestamps are written in UTC by the gateway.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("blocked_devices", |table| {
            table.uuid("id").primary();
            table.string("short_id").length(128);
            table.string("hwid").length(64);
            table.text("reason").nullable();
            table.timestamp("expires_at").nullable();
            table.jsonb("response_override").nullable();
            table.timestamp("created_at");
            table.timestamp("updated_at");
            table.big_integer("version").default(1);
            table.unique(["short_id", "hwid"]);
            table.index(["expires_at"]);
        })
        .await?;

    tx.schema()
        .create("app_settings", |table| {
            table.string("key").length(64).primary();
            table.jsonb("value");
            table.big_integer("version").default(1);
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await?;

    tx.schema()
        .create("audit_logs", |table| {
            table.id();
            table.string("operation").length(64);
            table.string("target_digest").length(64).nullable();
            table.jsonb("metadata").nullable();
            table.string("token_slot").length(16).nullable();
            table.timestamp("created_at");
            table.index(["created_at"]);
        })
        .await?;

    tx.schema()
        .create("management_auth", |table| {
            table.integer("id").primary();
            table.binary("current_token_hash");
            table.binary("previous_token_hash").nullable();
            table.timestamp("previous_token_expires_at").nullable();
            table.big_integer("version").default(1);
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await?;

    tx.schema()
        .create("gateway_state", |table| {
            table.integer("id").primary();
            table.big_integer("decision_epoch").default(0);
        })
        .await
}
