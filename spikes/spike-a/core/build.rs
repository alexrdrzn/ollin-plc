//! Generates P1–P4 (WAT → WASM, both byte orders) and the native reference
//! into OUT_DIR. The WAT text is kept next to the WASM for inspection.

use std::{env, fs, path::PathBuf};

use spike_a_gen::{native, programs, wat, Endian};

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let programs = programs::all();

    for p in &programs {
        for endian in [Endian::Big, Endian::Little] {
            let text = wat::emit(p, endian);
            let name = format!("{}_{}", p.id, endian.suffix());
            fs::write(out.join(format!("{name}.wat")), &text).unwrap();
            let bin = ::wat::parse_str(&text).unwrap_or_else(|e| panic!("{name}.wat: {e}"));
            fs::write(out.join(format!("{name}.wasm")), bin).unwrap();
        }
    }

    let mut src = native::emit(&programs, Endian::Big);
    src.push_str(&native::emit(&programs, Endian::Little));
    fs::write(out.join("native.rs"), src).unwrap();

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../gen/src");
}
