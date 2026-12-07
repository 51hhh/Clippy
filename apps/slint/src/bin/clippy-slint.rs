use clippy_platform::identity::PRODUCTION_IDENTITY;

fn main() -> anyhow::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--clean-models")
    {
        return clippy_slint::clean_models(&PRODUCTION_IDENTITY);
    }
    clippy_slint::run(&PRODUCTION_IDENTITY)
}
