//! `rewrite_workdir_paths` == bash `lib.sh` and `commit_message_from_report`
//! == bash `ai-task`, byte for byte (stdout and stderr), over one table of
//! inputs. Both functions are pure, so one fixture serves both sides; the
//! fixture root is bash's `$HOME` and Rust's `home`.
#[macro_use]
mod support;

use ai_core::worktree::*;
use pretty_assertions::assert_eq;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use support::launcher::Fixture;

/// Single-quoted for bash.
fn q(s: &[u8]) -> String {
    format!("'{}'", String::from_utf8_lossy(s).replace('\'', r"'\''"))
}

/// `{H}` home, `{R}` the repository, `{W}` its worktree alpha, `{L}` the
/// repository through a symlink.
struct Paths {
    home: PathBuf,
    repo: PathBuf,
    wt: PathBuf,
    link: PathBuf,
}

impl Paths {
    fn new(fx: &Fixture) -> Paths {
        let home = fx.root().to_path_buf();
        let repo = fx.git_repo("Projects/demo");
        let link = home.join("link");
        symlink(repo.parent().unwrap(), &link).unwrap();
        // Symlink loops: two links, a self-loop, three and seven links.
        let loops = home.join("loops");
        fs::create_dir(&loops).unwrap();
        symlink(loops.join("l2"), loops.join("l1")).unwrap();
        symlink(loops.join("l1"), loops.join("l2")).unwrap();
        symlink("self", loops.join("self")).unwrap();
        for i in 1..=7 {
            symlink(format!("c{}", i % 7 + 1), loops.join(format!("c{i}"))).unwrap();
        }
        for (a, b) in [("a1", "a3"), ("a2", "a1"), ("a3", "a2")] {
            symlink(b, loops.join(a)).unwrap();
        }
        Paths {
            wt: repo.join(".ai-worktrees/alpha"),
            link: link.join("demo"),
            home,
            repo,
        }
    }

    fn sub(&self, s: &[u8]) -> Vec<u8> {
        let mut out = s.to_vec();
        for (k, p) in [
            ("{H}", &self.home),
            ("{R}", &self.repo),
            ("{W}", &self.wt),
            ("{L}", &self.link),
        ] {
            out = replace(&out, k.as_bytes(), p.to_str().unwrap().as_bytes());
        }
        out
    }
}

fn replace(s: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// `(label, input, workdir, worktree, container)`, before `Paths::sub`.
const CASES: &[(&str, &[u8], &str, &str, &str)] = &[
    (
        "tilde",
        b"grep x ~/Projects/demo/app/A.php\n",
        "{R}/",
        "{W}",
        "",
    ),
    ("absolute", b"cat {R}/file.txt\n", "{R}/", "{W}", ""),
    (
        "$HOME",
        b"cd $HOME/Projects/demo && ls\n",
        "{R}/",
        "{W}",
        "",
    ),
    ("${HOME}", b"cd ${HOME}/Projects/demo\n", "{R}/", "{W}", ""),
    (
        "backticked",
        b"`git -C ~/Projects/demo diff`\n",
        "{R}/",
        "{W}",
        "",
    ),
    (
        "quoted",
        b"cat \"{R}/a\" '~/Projects/demo'\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "colon",
        b"see {R}: and ~/Projects/demo:12\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "dot",
        b"lives in {R}. Also ~/Projects/demo.\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "paren",
        b"(see ~/Projects/demo) ({R}/x)\n",
        "{R}",
        "{W}",
        "",
    ),
    ("dash", b"~/Projects/demo- and {R}-x\n", "{R}", "{W}", ""),
    (
        "sibling twice",
        b"cp {R}-old/a {R}/a; ls ~/Projects/demo-old ~/Projects/demo\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "in worktree",
        b"ls {W}/x ~/Projects/demo/.ai-worktrees/alpha\n",
        "{R}",
        "{W}",
        "",
    ),
    ("guard at end", b"ls {R}/.ai-worktrees\n", "{R}", "{W}", ""),
    (
        "second occurrence",
        b"a ~/Projects/demo b ~/Projects/demo/c\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "adjacent",
        b"{R}{R} ~/Projects/demo~/Projects/demo\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "no final newline",
        b"cd ~/Projects/demo\nls {R}",
        "{R}",
        "{W}",
        "",
    ),
    ("empty", b"", "{R}", "{W}", ""),
    ("blank lines", b"\n\n{R}\n\n", "{R}", "{W}", ""),
    (
        "crlf",
        b"cd ~/Projects/demo\r\ncat {R}/f\r\n\r\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "non-utf8",
        b"\xff{R}\xfe ~/Projects/demo/\xe9\n",
        "{R}",
        "{W}",
        "",
    ),
    (
        "symlinked",
        b"cd {L} && cat {R}/f ~/link/demo/g\n",
        "{L}/",
        "{W}",
        "",
    ),
    ("symlinked twice", b"{L}{R} {R}{L}\n", "{L}", "{W}", ""),
    (
        "longest wins",
        b"cd /opt/p/x/y /opt/p/z\n",
        "/opt/p",
        "/opt/p/.ai-worktrees/k",
        "/opt/p/x",
    ),
    (
        "tie keeps earlier",
        b"~/Projects/demo\n",
        "{R}",
        "{W}",
        "~/Projects/demo",
    ),
    (
        "outside home",
        b"cd /opt/proj/src && ls ~/Projects/demo\n",
        "/opt/proj",
        "/opt/proj/.ai-worktrees/k",
        "",
    ),
    (
        "container top",
        b"docker exec w bash -c \"cd /var/www/demo && pest\"\n",
        "{R}/",
        "{W}",
        "/var/www/demo/",
    ),
    (
        "container mid-path",
        b"cd /srv/var/www/demo\n",
        "{R}/",
        "{W}",
        "/var/www/demo",
    ),
    (
        "container subdirectory",
        b"cd /var/www/demo\n",
        "{R}/sub",
        "{R}/.ai-worktrees/delta/sub",
        "/var/www/demo",
    ),
    ("container root", b"cd /\n", "{R}", "{W}", "/"),
    ("unrelated", b"nothing to see\n", "{R}", "{W}", ""),
    (
        "loop two links",
        b"cd {H}/loops/l1/x ~/loops/l1/x {H}/loops/l2/x\n",
        "{H}/loops/l1/x",
        "{H}/loops/l1/x/.ai-worktrees/k",
        "/srv/app",
    ),
    (
        "loop self",
        b"cd {H}/loops/self/y ~/loops/self/y\n",
        "{H}/loops/self/y",
        "{W}",
        "/srv/app",
    ),
    (
        "loop self as top",
        b"cd /srv/app ~/loops/self\n",
        "{H}/loops/self",
        "{H}/loops/self/.ai-worktrees/k",
        "/srv/app",
    ),
    (
        "loop three links",
        b"cd {H}/loops/a1/z {H}/loops/a2/z\n",
        "{H}/loops/a1/z",
        "{W}",
        "/srv/app",
    ),
    (
        "loop seven links",
        b"cd {H}/loops/c1/z {H}/loops/c7/z /srv/app\n",
        "{H}/loops/c1/z",
        "{H}/loops/c7/z/.ai-worktrees/k",
        "/srv/app",
    ),
];

#[test]
fn rewrite_matches_bash_cases() {
    bashref_test!();
    let fx = Fixture::new();
    let p = Paths::new(&fx);
    let input_file = fx.root().join("rw-input");
    for &(label, input, workdir, wt, container) in CASES {
        let (input, workdir, wt, container) = (
            p.sub(input),
            p.sub(workdir.as_bytes()),
            p.sub(wt.as_bytes()),
            p.sub(container.as_bytes()),
        );
        fs::write(&input_file, &input).unwrap();
        let bash = fx.bash_lib(&format!(
            "rewrite_workdir_paths {} {} {} < {}",
            q(&workdir),
            q(&wt),
            q(&container),
            q(input_file.to_str().unwrap().as_bytes())
        ));
        assert!(bash.status.success(), "{label}: bash failed");
        let mut err = Vec::new();
        let out = rewrite_workdir_paths(
            &input,
            Path::new(std::str::from_utf8(&workdir).unwrap()),
            Path::new(std::str::from_utf8(&wt).unwrap()),
            std::str::from_utf8(&container).unwrap(),
            &p.home,
            &mut err,
        );
        assert_eq!(
            (
                String::from_utf8_lossy(&bash.stdout),
                String::from_utf8_lossy(&bash.stderr)
            ),
            (String::from_utf8_lossy(&out), String::from_utf8_lossy(&err)),
            "{label}"
        );
        assert_eq!(bash.stdout, out, "{label}: stdout bytes");
        assert_eq!(bash.stderr, err, "{label}: stderr bytes");
    }
}

const REPORTS: &[(&str, &[u8])] = &[
    (
        "to next heading",
        b"# R\n## Suggested Commit Message\n\nfix: a\n\nbody\n\n## Next\nx\n",
    ),
    (
        "to rule, fenced",
        b"## Suggested Commit Message\n```text\n  \nfeat: b\n```\n\n---\nafter\n",
    ),
    (
        "rule with spaces",
        b"## Suggested Commit Message\nc\n---  \t\nd\n",
    ),
    (
        "narrow terminators",
        b"## Suggested Commit Message\n~~~\nc\n### x\n----\n##x\n~~~",
    ),
    (
        "indented fence",
        b"## Suggested Commit Message\n   ```\nc\n\t~~~ x\n",
    ),
    ("no section", b"## Summary\nok\n"),
    ("empty", b""),
    (
        "empty section",
        b"## Suggested Commit Message\n\n  \n## Next\n",
    ),
    (
        "crlf",
        b"## Suggested Commit Message\r\n\r\nd\r\n\r\n---\r\ne\r\n",
    ),
    (
        "repeated heading",
        b"## Suggested Commit Messages\na\n## Suggested Commit Message\nb\n",
    ),
    (
        "vertical tab blank",
        b"## Suggested Commit Message\n\x0b\ne\n\x0c\n",
    ),
    ("non-utf8", b"## Suggested Commit Message\n\xff fix\n"),
    ("no final newline", b"## Suggested Commit Message\nlast"),
];

#[test]
fn commit_message_matches_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let file = fx.root().join("report.md");
    for &(label, report) in REPORTS {
        fs::write(&file, report).unwrap();
        let bash = fx.bash_lib(&format!(
            "eval \"$(sed -n '/^commit_message_from_report() {{/,/^}}/p' \"$HOME/app/ai-task\")\"; commit_message_from_report {}",
            q(file.to_str().unwrap().as_bytes())
        ));
        assert!(bash.status.success(), "{label}: bash failed");
        assert!(bash.stderr.is_empty(), "{label}: bash stderr");
        let out = commit_message_from_report(report);
        assert_eq!(
            String::from_utf8_lossy(&bash.stdout),
            String::from_utf8_lossy(&out),
            "{label}"
        );
        assert_eq!(bash.stdout, out, "{label}: bytes");
    }
}
