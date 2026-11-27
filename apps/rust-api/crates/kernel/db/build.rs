//! Rebuilds the crate when a migration is added or changed: `sqlx::migrate!` embeds the files of
//! `apps/rust-api/migrations` at compile time (`rb_kernel_db::MIGRATOR`).

fn main() {
    println!("cargo:rerun-if-changed=../../../migrations");
}
