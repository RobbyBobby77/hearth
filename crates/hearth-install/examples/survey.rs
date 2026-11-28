//! Runs extraction and install analysis on a folder of archives.
//! cargo run -p hearth-install --example survey -- <archive dir> [game id]
//!
//! `oblivionremastered`, `kingdomcomedeliverance2`, `monsterhunterwilds`,
//! `eldenring`, and `hogwartslegacy` are valid game ids (the default is cyberpunk2077).

use hearth_core::{GameId, noop_sink};
use hearth_install::{Analysis, analyze, extract_for_game};
use std::sync::atomic::AtomicBool;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: survey <archive dir> [game id, e.g. oblivionremastered, kingdomcomedeliverance2, monsterhunterwilds, eldenring, or hogwartslegacy]");
    let id = GameId::new(args.next().unwrap_or_else(|| "cyberpunk2077".into()));
    let game = hearth_games::find_game(&id).unwrap_or_else(|| panic!("unknown Hearth game: {id}"));
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .expect("read archive dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    entries.sort();
    let (mut simple, mut fomod, mut manual, mut failed) = (0, 0, 0, 0);
    for archive in &entries {
        let name = archive.file_name().unwrap().to_string_lossy();
        let temp = tempfile::tempdir().expect("temp dir");
        if let Err(e) = extract_for_game(archive, temp.path(), noop_sink(), &AtomicBool::new(false), &game) {
            failed += 1;
            println!("EXTRACT FAILED  {name}: {e}");
            continue;
        }
        match analyze(temp.path(), &game) {
            Ok(Analysis::Simple { .. }) => simple += 1,
            Ok(Analysis::Fomod { .. }) => fomod += 1,
            Ok(Analysis::NeedsManual { tree }) => {
                manual += 1;
                println!("MANUAL  {name}");
                for f in tree.iter().take(40) {
                    println!("    {f}");
                }
                if tree.len() > 40 {
                    println!("    ... +{}", tree.len() - 40);
                }
            }
            Err(e) => {
                failed += 1;
                println!("ANALYZE FAILED  {name}: {e}");
            }
        }
    }
    println!(
        "\n{} archives: {simple} simple, {fomod} fomod, {manual} manual, {failed} failed",
        entries.len()
    );
}
