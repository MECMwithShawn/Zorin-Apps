//! Dump the model of a .docx (Debug, pretty) to stdout.
//!
//! `cargo run -p aw-docx --example docx_dump -- in.docx`

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(input) = std::env::args().nth(1) else {
        eprintln!("usage: docx_dump <in.docx>");
        std::process::exit(2);
    };
    let bytes = std::fs::read(input)?;
    let (doc, report) = aw_docx::read_docx(&bytes)?;
    println!("{report:#?}\n{doc:#?}");
    Ok(())
}
