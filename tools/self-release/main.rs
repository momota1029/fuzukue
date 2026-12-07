fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    toryo_core::update_channel::developer::run(&args)
}
