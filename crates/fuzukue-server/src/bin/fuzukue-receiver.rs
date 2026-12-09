#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    fuzukue_server::enrollment_receiver::run(std::env::args_os().skip(1).collect()).await
}
