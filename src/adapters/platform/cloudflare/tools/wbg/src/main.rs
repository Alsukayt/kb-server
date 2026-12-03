// Usage: wbg <input.wasm> <out-dir>
// Same as: wasm-bindgen --target bundler --out-name index --no-typescript <input> --out-dir <out-dir>
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        anyhow::bail!("usage: wbg <input.wasm> <out-dir>");
    }
    let mut b = wasm_bindgen_cli_support::Bindgen::new();
    b.input_path(&args[1])
        .bundler(true)?
        .out_name("index")
        .typescript(false);
    b.generate(&args[2])?;
    Ok(())
}
