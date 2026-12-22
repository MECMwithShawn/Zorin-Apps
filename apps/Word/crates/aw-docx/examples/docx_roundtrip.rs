//! Read a .docx, write it back, and report whether a second read gives the same model.
//!
//! `cargo run -p aw-docx --example docx_roundtrip -- in.docx [out.docx]`

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let Some(input) = args.get(1) else {
        eprintln!("usage: docx_roundtrip <in.docx> [out.docx]");
        std::process::exit(2);
    };
    let bytes = std::fs::read(input)?;
    let (doc, report) = aw_docx::read_docx(&bytes)?;
    println!("report: {report:?}");
    let out = aw_docx::write_docx(&doc)?;
    if let Some(path) = args.get(2) {
        std::fs::write(path, &out)?;
    }
    let (doc2, _) = aw_docx::read_docx(&out)?;
    println!("round trip equal: {}", doc == doc2);
    let out2 = aw_docx::write_docx(&doc2)?;
    println!("second write identical: {}", out == out2);
    Ok(())
}
