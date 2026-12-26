//! `orion-pack FOLDER OUT`: packs a release folder into the setup's payload.
fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, out] = args.as_slice() else {
        eprintln!("usage: orion-pack FOLDER OUT");
        return 2.into();
    };
    match orion_setup::pack(std::path::Path::new(folder)).and_then(|bytes| std::fs::write(out, &bytes).map(|()| bytes.len()).map_err(|e| e.to_string())) {
        Ok(size) => {
            println!("{size} bytes");
            0.into()
        }
        Err(error) => {
            eprintln!("orion-pack: {error}");
            1.into()
        }
    }
}
