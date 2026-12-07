use clippy_platform::identity::SLINT_QA_IDENTITY;

fn main() -> anyhow::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--clean-models")
    {
        return clippy_slint::clean_models(&SLINT_QA_IDENTITY);
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--probe-capture")
    {
        let started = std::time::Instant::now();
        let outputs = clippy_platform::capture::freeze()?;
        println!("freeze_ms={:.1}", started.elapsed().as_secs_f64() * 1000.0);
        for frame in outputs {
            let geometry = frame.output.geometry();
            let (width, height) = frame.output.size();
            println!(
                "{}: logical={}x{}@{},{} pixels={}x{}",
                frame.output.name(),
                geometry.width,
                geometry.height,
                geometry.x,
                geometry.y,
                width,
                height,
            );
        }
        return Ok(());
    }
    clippy_slint::run(&SLINT_QA_IDENTITY)
}
