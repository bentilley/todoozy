use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

pub struct EditorCommand {
    editor: OsString,
    editor_name: String,
    args: Vec<OsString>,
}

impl EditorCommand {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let editor = std::env::var_os("EDITOR")
            .or_else(|| std::env::var_os("VISUAL"))
            .unwrap_or_else(|| OsString::from("vi"));

        let editor_name = std::path::Path::new(&editor)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| editor.to_string_lossy().into_owned());

        Ok(EditorCommand {
            editor,
            editor_name,
            args: vec![],
        })
    }

    pub fn with_location(mut self, file_path: impl AsRef<Path>, line_num: usize) -> Self {
        let file_path = file_path.as_ref();
        self.args = match self.editor_name.as_str() {
            // Vim-style editors: +<line> <file>
            "vi" | "vim" | "nvim" | "neovim" | "gvim" | "mvim" => {
                vec![
                    OsString::from(format!("+{}", line_num)),
                    file_path.as_os_str().to_os_string(),
                ]
            }
            // Emacs-style: +<line> <file>
            "emacs" | "emacsclient" => {
                vec![
                    OsString::from(format!("+{}", line_num)),
                    file_path.as_os_str().to_os_string(),
                ]
            }
            // VS Code style: --goto <file>:<line> --wait
            "code" | "code-insiders" => vec![
                OsString::from("--goto"),
                file_at_line(file_path, line_num),
                OsString::from("--wait"),
            ],
            // Nano: +<line> <file>
            "nano" => {
                vec![
                    OsString::from(format!("+{}", line_num)),
                    file_path.as_os_str().to_os_string(),
                ]
            }
            // Sublime Text: <file>:<line> --wait
            "subl" | "sublime_text" => {
                vec![file_at_line(file_path, line_num), OsString::from("--wait")]
            }
            // Default: try +<line> syntax (works for many editors)
            _ => vec![
                OsString::from(format!("+{}", line_num)),
                file_path.as_os_str().to_os_string(),
            ],
        };

        self
    }

    /// Open an editor on multiple locations. The cursor lands on the first location; what happens
    /// with the rest depends on the editor:
    ///
    /// - vim-style: a quickfix list with one entry per location (title as the entry text)
    /// - emacs / VS Code / Sublime: per-file line arguments
    /// - others: `+line` applies to the first file, remaining files are appended as plain arguments
    ///
    /// `locations` is (path, line, title) per todo, in display order; duplicate file arguments are
    /// deduped.
    pub fn with_locations<P: AsRef<Path>>(mut self, locations: &[(P, usize, String)]) -> Self {
        match locations {
            [] => self,
            [(path, line, _)] => self.with_location(path, *line),
            _ => {
                self.args = match self.editor_name.as_str() {
                    "vi" | "vim" | "nvim" | "neovim" | "gvim" | "mvim" => {
                        let entries = locations
                            .iter()
                            .map(|(path, line, title)| {
                                format!(
                                    "{{'filename': '{}', 'lnum': {}, 'text': '{}'}}",
                                    vim_escape(&path.as_ref().to_string_lossy()),
                                    line,
                                    vim_escape(title),
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        let mut args = vec![OsString::from(format!(
                            "+call setqflist([{}]) | cfirst",
                            entries
                        ))];
                        args.extend(dedup_files(locations));
                        args
                    }
                    // Emacs: +line applies to the file that follows it.
                    "emacs" | "emacsclient" => locations
                        .iter()
                        .flat_map(|(path, line, _)| {
                            vec![
                                OsString::from(format!("+{}", line)),
                                path.as_ref().as_os_str().to_os_string(),
                            ]
                        })
                        .collect(),
                    // VS Code: --goto with per-file file:line
                    "code" | "code-insiders" => {
                        let mut args = vec![OsString::from("--goto")];
                        args.extend(
                            dedup_locations(locations).map(|(path, line)| file_at_line(path, line)),
                        );
                        args.push(OsString::from("--wait"));
                        args
                    }
                    // Sublime Text: per-file file:line
                    "subl" | "sublime_text" => {
                        let mut args: Vec<OsString> = dedup_locations(locations)
                            .map(|(path, line)| file_at_line(path, line))
                            .collect();
                        args.push(OsString::from("--wait"));
                        args
                    }
                    // Default: +line applies to the first file only.
                    _ => {
                        let mut args = Vec::new();
                        if let Some((_, line, _)) = locations.first() {
                            args.push(OsString::from(format!("+{}", line)));
                        }
                        args.extend(dedup_files(locations));
                        args
                    }
                };
                self
            }
        }
    }

    pub fn execute(&self) -> Result<(), Box<dyn std::error::Error>> {
        let status = Command::new(&self.editor).args(&self.args).status();

        match status {
            Ok(exit_status) => {
                if !exit_status.success() {
                    return Err(format!(
                        "Editor exited with code {}",
                        exit_status.code().unwrap_or(1)
                    )
                    .into());
                }
            }
            Err(e) => {
                return Err(format!(
                    "Failed to launch editor '{}': {}",
                    self.editor.to_string_lossy(),
                    e
                )
                .into());
            }
        }

        Ok(())
    }
}

fn file_at_line(file_path: &Path, line_num: usize) -> OsString {
    let mut arg = file_path.as_os_str().to_os_string();
    arg.push(":");
    arg.push(line_num.to_string());
    arg
}

/// Escape a string for a single-quoted Vimscript string literal
/// (`'` doubles up).
fn vim_escape(s: &str) -> String {
    s.replace('\'', "''")
}

/// File arguments for `locations`, deduped, first occurrence wins.
fn dedup_files<'a, P: AsRef<Path>>(locations: &'a [(P, usize, String)]) -> Vec<OsString> {
    let mut seen = std::collections::HashSet::new();
    locations
        .iter()
        .filter_map(|(path, _, _)| {
            let os = path.as_ref().as_os_str().to_os_string();
            seen.insert(os.clone()).then_some(os)
        })
        .collect()
}

/// Iterator over (path, line) deduped by path, first occurrence wins.
fn dedup_locations<'a, P: AsRef<Path>>(
    locations: &'a [(P, usize, String)],
) -> impl Iterator<Item = (&'a Path, usize)> {
    let mut seen = std::collections::HashSet::new();
    locations.iter().filter_map(move |(path, line, _)| {
        seen.insert(path.as_ref().as_os_str().to_os_string())
            .then_some((path.as_ref(), *line))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn editor(editor_name: &str) -> EditorCommand {
        EditorCommand {
            editor: OsString::from(editor_name),
            editor_name: editor_name.to_string(),
            args: vec![],
        }
    }

    fn locations() -> Vec<(PathBuf, usize, String)> {
        vec![
            (PathBuf::from("src/a.rs"), 10, "fix the bug".to_string()),
            (PathBuf::from("src/b.rs"), 20, "o'neill's task".to_string()),
            (PathBuf::from("src/a.rs"), 42, "another in a.rs".to_string()),
        ]
    }

    fn arg_strings(cmd: &EditorCommand) -> Vec<String> {
        cmd.args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn test_vim_locations_build_quickfix() {
        let cmd = editor("vim").with_locations(&locations());
        let args = arg_strings(&cmd);

        let qf = &args[0];
        assert!(qf.starts_with("+call setqflist(["));
        assert!(qf.contains("{'filename': 'src/a.rs', 'lnum': 10, 'text': 'fix the bug'}"));
        assert!(qf.contains("'lnum': 42"));
        assert!(qf.contains("'text': 'o''neill''s task'"), "vim escaping");
        assert!(qf.ends_with("]) | cfirst"));

        // Files deduped in the buffer list
        assert_eq!(&args[1..], ["src/a.rs", "src/b.rs"]);
    }

    #[test]
    fn test_emacs_locations_per_file_line() {
        let cmd = editor("emacs").with_locations(&locations());
        let args = arg_strings(&cmd);
        assert_eq!(
            args,
            vec!["+10", "src/a.rs", "+20", "src/b.rs", "+42", "src/a.rs"]
        );
    }

    #[test]
    fn test_code_locations_per_file_goto() {
        let cmd = editor("code").with_locations(&locations());
        let args = arg_strings(&cmd);
        assert_eq!(args, vec!["--goto", "src/a.rs:10", "src/b.rs:20", "--wait"]);
    }

    #[test]
    fn test_default_editor_first_line_only() {
        let cmd = editor("nano").with_locations(&locations());
        let args = arg_strings(&cmd);
        assert_eq!(args, vec!["+10", "src/a.rs", "src/b.rs"]);
    }

    #[test]
    fn test_single_location_matches_with_location() {
        let one = &locations()[..1];
        let cmd = editor("vim").with_locations(one);
        let args = arg_strings(&cmd);
        assert_eq!(args, vec!["+10", "src/a.rs"]);
    }
}
