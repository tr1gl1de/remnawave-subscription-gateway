use laravel::db::AnyTransaction;

/// Access policies of locked subscriptions and the journal of refused connection attempts.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("subscription_access_policies", |table| {
            table.uuid("id").primary();
            table.string("short_id").length(128).unique();
            table.boolean("locked");
            table.jsonb("allowed_hwids");
            table.timestamp("enrollment_until").nullable();
            table.big_integer("revision");
            table.jsonb("response_override").nullable();
            // The decision epoch of the commit that wrote this version.
            table.big_integer("epoch");
            table.timestamp("created_at");
            table.timestamp("updated_at");
        })
        .await?;

    tx.schema()
        .create("subscription_access_attempts", |table| {
            table.id();
            table.string("short_id").length(128);
            table.string("hwid").length(64);
            table.string("device_model").length(128).nullable();
            table.string("platform").length(64).nullable();
            table.string("os_version").length(64).nullable();
            table.string("user_agent").length(256).nullable();
            table.big_integer("attempts").default(1);
            table.timestamp("first_seen_at");
            table.timestamp("last_seen_at");
            table.unique(["short_id", "hwid"]);
            table.index(["last_seen_at"]);
        })
        .await
}
