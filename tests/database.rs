//! Pools from Doctrine URLs, against real databases: `docker compose up -d`.

use crab_worker::database;

#[tokio::test]
#[ignore = "needs PostgreSQL: docker compose up -d"]
async fn connects_to_postgres_from_a_doctrine_url() {
    let url = "postgresql://postgres:postgres@localhost:5432/postgres?serverVersion=17&charset=utf8";
    let db = database::postgres_from_url(url, 1).await.unwrap();

    let one: i32 = sqlx::query_scalar("SELECT 1").fetch_one(&db).await.unwrap();
    assert_eq!(one, 1);
}

#[tokio::test]
#[ignore = "needs MariaDB: docker compose up -d"]
async fn connects_to_mariadb_from_a_doctrine_url() {
    let url = "mysql://app:app@127.0.0.1:3306/app?serverVersion=11.4.2-MariaDB&charset=utf8mb4";
    let db = database::mysql_from_url(url, 1).await.unwrap();

    sqlx::query("CREATE TEMPORARY TABLE orders (id BIGINT PRIMARY KEY, status VARCHAR(20) NOT NULL)")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO orders VALUES (?, ?)")
        .bind(1_i64)
        .bind("placed")
        .execute(&db)
        .await
        .unwrap();

    let status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = 1")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(status, "placed");
}
