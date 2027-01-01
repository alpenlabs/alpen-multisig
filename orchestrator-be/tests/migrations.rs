use sqlx::{migrate::Migrate, Connection, Executor, PgConnection};

const PROPOSAL: &str = "
    INSERT INTO proposals (action_id, seq_no, authority, status, action_hex, required_signatures)
    VALUES ('update', 1, 'council', 'pending', '010a', 2);
    INSERT INTO proposal_signatures (action_id, signer_pubkey, signature_hex)
    VALUES ('update', 'signer', 'signature');
    INSERT INTO broadcast_attempts (action_id, commit_txid, reveal_txid)
    VALUES ('update', 'commit', 'reveal');
";

const PAYOUTS: &str = "
    INSERT INTO payout_admin_bundles VALUES ('payout', 'bundle');
    INSERT INTO payout_admin_past VALUES ('confirmed', 123);
";

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn postgres_coordinator_upgrades_and_restarts() -> anyhow::Result<()> {
    let url = std::env::var("TEST_DATABASE_URL")?;
    let mut connection = PgConnection::connect(&url).await?;
    let migrations = sqlx::migrate!();

    for (release, last_version) in [
        ("empty", 0),
        ("v0.4.1", 20261014120000),
        ("v0.5.0-rc.1", 20261127000000),
        ("payout bundles", 20261210000000),
        ("ASM v0.5 bundles", 20261225000000),
    ] {
        let mut database = connection.begin().await?;
        database
            .execute(
                "CREATE SCHEMA coordinator_upgrade;
                 SET LOCAL search_path TO coordinator_upgrade",
            )
            .await?;

        if last_version != 0 {
            database.ensure_migrations_table().await?;

            for migration in migrations
                .iter()
                .take_while(|migration| migration.version <= last_version)
            {
                database.apply(migration).await?;
            }

            if last_version < 20261225000000 {
                database.execute(PROPOSAL).await?;
            } else {
                database
                    .execute("INSERT INTO asm_admin_bundles VALUES ('old', 'council', 'signed')")
                    .await?;
            }
        }

        if release == "v0.5.0-rc.1" {
            database
                .execute("INSERT INTO payout_admin_records VALUES ('old', 1, 'record', NULL)")
                .await?;
        }

        if 20261210000000 <= last_version {
            database.execute(PAYOUTS).await?;
        }

        migrations.run(&mut *database).await?;
        database
            .execute("INSERT INTO asm_bundles VALUES ('update', 'council', 'signed')")
            .await?;
        migrations.run(&mut *database).await?;

        for table in [
            "broadcast_attempts",
            "proposal_signatures",
            "proposals",
            "payout_admin_records",
            "asm_admin_bundles",
        ] {
            let removed: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NULL")
                .bind(table)
                .fetch_one(&mut *database)
                .await?;
            assert!(removed, "{release} still has {table}");
        }

        let bundles: Vec<(String, String, String)> =
            sqlx::query_as("SELECT id, role, body FROM asm_bundles")
                .fetch_all(&mut *database)
                .await?;
        let expected = ("update".into(), "council".into(), "signed".into());
        assert_eq!(bundles, [expected], "{release}");

        if 20261210000000 <= last_version {
            let body: String =
                sqlx::query_scalar("SELECT body FROM payout_admin_bundles WHERE id = 'payout'")
                    .fetch_one(&mut *database)
                    .await?;
            let block_time: i64 = sqlx::query_scalar(
                "SELECT block_time FROM payout_admin_past WHERE txid = 'confirmed'",
            )
            .fetch_one(&mut *database)
            .await?;
            assert_eq!(body, "bundle");
            assert_eq!(block_time, 123);
        }

        database.rollback().await?;
    }

    Ok(())
}
