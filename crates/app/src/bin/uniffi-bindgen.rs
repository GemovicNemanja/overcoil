//! The bindings generator for the native shells, run by the shell's build against the static
//! library this crate was built into. It exists only with the `bindgen` feature.

fn main() {
    uniffi::uniffi_bindgen_main()
}
