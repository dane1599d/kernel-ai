//! Compiles the spike's module and component for native code and for Pulley,
//! signs each `.cwasm`, and writes them with the public key beside the spike
//! crate. Then it runs the Pulley component here, as the ring-3 program will,
//! so a wrong answer or trap shows before a boot.

use ed25519_compact::{KeyPair, Seed};
use spike_wasmtime_nostd::{Kind, component};

fn main() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../s14-2");
    let module = wat::parse_str(spike_wasmtime_nostd::WAT).expect("module wat");
    let comp = wat::parse_str(component::WAT).expect("component wat");
    let keys = KeyPair::from_seed(Seed::new([7; 32]));
    std::fs::write(format!("{dir}/public.key"), keys.pk.as_ref()).expect("key");
    for (name, kind) in [("native", Kind::Native), ("pulley", Kind::Pulley)] {
        let config = spike_wasmtime_nostd::config(kind).expect("config");
        let engine = wasmtime::Engine::new(&config).expect("engine");
        for (file, bytes) in [
            (
                name.to_string(),
                engine.precompile_module(&module).expect("module"),
            ),
            (
                format!("{name}-component"),
                engine.precompile_component(&comp).expect("component"),
            ),
        ] {
            let sig = keys.sk.sign(&bytes, None);
            std::fs::write(format!("{dir}/{file}.cwasm"), &bytes).expect("write");
            std::fs::write(format!("{dir}/{file}.cwasm.sig"), sig.as_ref()).expect("sig");
            println!("{file}: {} bytes", bytes.len());
        }
    }
    let cwasm = std::fs::read(format!("{dir}/pulley-component.cwasm")).expect("read");
    let sig = std::fs::read(format!("{dir}/pulley-component.cwasm.sig")).expect("read");
    let start = std::time::Instant::now();
    let clock = || start.elapsed().as_nanos() as u64;
    let report = component::run(Kind::Pulley, &cwasm, &sig, keys.pk.as_ref(), &clock)
        .expect("the Pulley component runs here");
    println!("{report:?}");
    component::check(&report).expect("the Pulley component's answers");
    println!("pulley-component: every answer and trap right on this host");
}
