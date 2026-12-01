use brotli::CompressorWriter;
use std::{
    env,
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::PathBuf,
};

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("存在清单目录"));
    let font_path =
        manifest_dir.join("../../apps/legacy-tauri/native/assets/fonts/NotoSansCJKsc-Medium.otf");
    println!("cargo::rerun-if-changed={}", font_path.display());

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("存在 OUT_DIR"));
    let out_path = out_dir.join("noto-sans-cjk-sc-medium.br");

    let font_file = File::open(&font_path).expect("应能打开内嵌 CJK 字库");
    let raw_len = u32::try_from(font_file.metadata().expect("应能读取字库大小").len())
        .expect("字库体积不超过 u32");

    let mut reader = BufReader::new(font_file);
    let out_file = File::create(&out_path).expect("应能创建压缩字库输出");
    let mut writer = BufWriter::new(out_file);
    writer
        .write_all(&raw_len.to_le_bytes())
        .expect("应能写入字库长度头");
    let mut encoder = CompressorWriter::new(writer, 65_536, 9, 22);
    std::io::copy(&mut reader, &mut encoder).expect("字库 Brotli 压缩失败");
    let mut writer = encoder.into_inner();
    writer.flush().expect("刷新字库输出失败");
}
