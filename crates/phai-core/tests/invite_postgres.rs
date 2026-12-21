use phai_core::storage::postgres::PostgresStore;
use phai_core::test_support::postgres::PostgresCluster;
use phai_core::{open_invite, seal_invite, AppConfig, Invite};

fn member_role_sql() -> String {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/postgres/member-role.sql");
    std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

#[test]
fn invite_postgres_sealed_invite_round_trips_and_rejects_wrong_passphrase() {
    let url = "postgres://phai_member:synthetic-pass@db.example:5432/phai";
    let invite = Invite::new(url, "esposa", "rw", "MacBook Esposa");
    let token = seal_invite(&invite, "correct horse battery").expect("seal invite");

    let opened = open_invite(&token, "correct horse battery").expect("open invite");
    assert_eq!(opened.database_url, url);
    assert_eq!(opened.actor_id, "esposa");
    assert_eq!(opened, invite);
    assert!(open_invite(&token, "wrong passphrase").is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn invite_postgres_member_role_reads_writes_and_cannot_ddl_or_create_role() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let config = AppConfig {
        database_url: Some(cluster.url().to_string()),
        actor_id: "invite-postgres".to_string(),
        ..Default::default()
    };
    phai_core::migrations::run_migrations(&store, &config)
        .await
        .expect("apply Postgres migrations");
    drop(store);

    let (admin, admin_connection) = tokio_postgres::connect(cluster.url(), tokio_postgres::NoTls)
        .await
        .expect("connect as cluster owner");
    let admin_task = tokio::spawn(async move {
        let _ = admin_connection.await;
    });
    admin
        .batch_execute(&member_role_sql())
        .await
        .expect("apply ops/postgres/member-role.sql");
    admin
        .batch_execute(&member_role_sql())
        .await
        .expect("member-role.sql is idempotent");
    admin
        .batch_execute("CREATE TABLE invite_postgres_later_table (id INTEGER)")
        .await
        .expect("owner creates a table after the script, as a later migration would");
    admin
        .batch_execute(
            "CREATE ROLE invite_postgres_login LOGIN PASSWORD 'synthetic-login-pass' \
             IN ROLE phai_member;",
        )
        .await
        .expect("create login in member role");

    let member_url = format!(
        "postgres://invite_postgres_login@{}:{}/{}",
        cluster.host(),
        cluster.port(),
        cluster.database()
    );
    let (member, member_connection) = tokio_postgres::connect(&member_url, tokio_postgres::NoTls)
        .await
        .expect("connect as member login");
    let member_task = tokio::spawn(async move {
        let _ = member_connection.await;
    });

    member
        .batch_execute(
            "INSERT INTO split_review_policies \
             (policy_id, name, match_type, match_value, status, actor_id, \
              idempotency_key, metadata_json, created_at, updated_at) \
             VALUES ('invite_postgres_policy', 'synthetic policy', 'exact', \
                     'synthetic', 'active', 'invite-postgres', \
                     'invite-postgres-policy', '{}'::jsonb, now(), now())",
        )
        .await
        .expect("member can INSERT an application table");
    let row = member
        .query_one(
            "SELECT name FROM split_review_policies \
             WHERE policy_id = 'invite_postgres_policy'",
            &[],
        )
        .await
        .expect("member can SELECT an application table");
    assert_eq!(row.get::<_, String>(0), "synthetic policy");

    member
        .batch_execute("INSERT INTO invite_postgres_later_table (id) VALUES (1)")
        .await
        .expect("member can write a table created after the script");

    assert!(
        member
            .batch_execute("CREATE TABLE invite_postgres_should_not_exist (id INTEGER)")
            .await
            .is_err(),
        "member role must not create tables"
    );
    assert!(
        member
            .batch_execute("DELETE FROM schema_versions")
            .await
            .is_err(),
        "member role must not touch the migration bookkeeping"
    );
    assert!(
        member
            .batch_execute("CREATE ROLE invite_postgres_should_not_exist")
            .await
            .is_err(),
        "member role must not create roles"
    );

    drop(member);
    member_task.abort();
    let _ = member_task.await;
    drop(admin);
    admin_task.abort();
    let _ = admin_task.await;
    drop(cluster);
}
