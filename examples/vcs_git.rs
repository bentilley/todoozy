// Example: Run git VCS backend on the current repository
//
// Usage: cargo run --example vcs_git

use std::env;
use todoozy::provider::vcs::create_vcs_backend;

fn main() {
    let args: Vec<String> = env::args().collect();
    dbg!(&args);

    let path = if args.len() >= 2 {
        std::path::PathBuf::from(args[1].clone())
    } else {
        env::current_dir().expect("failed to get current dir")
    };

    let cutoff = if args.len() >= 3 {
        Some(args[2].clone())
    } else {
        None
    };

    println!("Creating Git backend for path: {}", path.display());
    let provider = match create_vcs_backend(&path, "TODO", cutoff) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    };

    println!("Scanning git history for TODOs");

    let todos = match provider.get_all_todos() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Error scanning TODOs: {}", e);
            std::process::exit(1);
        }
    };

    println!("Found {} TODOs:\n", todos.len());

    // Sort by ref
    let todos = todos.into_sorted(|a, b| a.ref_hash().cmp(&b.ref_hash()));

    for todo in todos {
        println!("{}", todo);
    }
}
