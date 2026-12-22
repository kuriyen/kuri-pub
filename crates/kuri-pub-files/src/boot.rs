//! What starts this program at every boot: a unit for a machine that systemd
//! starts, and a script for any other.
//!
//! They are printed, and whoever installs the program puts them where the
//! machine looks (docs/files.md, "Starting at boot"). Both start the program
//! again when it ends by itself. An update needs neither to know: the program
//! that is started is the one that has the name.

use std::path::Path;

use crate::local::Paths;

/// `path`, as both a unit and a script take it.
///
/// The characters that mean something to either are refused, rather than
/// written in two ways that no one would try until a boot fails.
fn plain(path: &Path) -> Result<&str, String> {
    let text = path.to_str().ok_or("not UTF-8");
    let bad = |c: char| c.is_control() || "'\"\\$`%".contains(c);
    match text {
        Ok(text) if !text.contains(bad) => Ok(text),
        _ => Err(format!(
            "{}: its path has a character that what starts a machine reads otherwise",
            path.display()
        )),
    }
}

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// The unit for systemd, from version 209 on.
pub fn unit(paths: &Paths) -> Result<String, String> {
    let (program, config) = (plain(&paths.program)?, plain(&paths.config)?);
    let mut needs = Vec::new();
    for folder in [&paths.program, &paths.config, &paths.own].map(|at| folder(at)) {
        let folder = format!("\"{}\"", plain(folder)?);
        if !needs.contains(&folder) {
            needs.push(folder);
        }
    }
    let needs = needs.join(" ");
    Ok(format!(
        "\
# Starts pub's services at boot. Made by `kuri-pub-files unit`.
[Unit]
Description=pub's services on the machine that has the files
RequiresMountsFor={needs}
Wants=network-online.target
After=network-online.target

[Service]
ExecStart=\"{program}\" \"{config}\"
Restart=always
RestartSec=5
KillMode=mixed
TimeoutStopSec=30

[Install]
WantedBy=multi-user.target
"
    ))
}

/// The script for a machine without systemd: an init script, which anything
/// that runs a command at boot can start as well.
pub fn script(paths: &Paths) -> Result<String, String> {
    let paths = [&paths.program, &paths.config, &paths.own];
    let [program, config, own] = paths.map(|path| plain(path));
    let (program, config, own) = (program?, config?, own?);
    Ok(format!(
        "\
#!/bin/sh
# Starts pub's services at boot. Made by `kuri-pub-files script`.
### BEGIN INIT INFO
# Provides:          kuri-pub-files
# Required-Start:    $local_fs $network
# Required-Stop:     $local_fs $network
# Default-Start:     2 3 4 5
# Default-Stop:      0 1 6
# Short-Description: pub's services on the machine that has the files
### END INIT INFO

program='{program}'
config='{config}'
own='{own}'
{SCRIPT}"
    ))
}

/// The part of the script that is the same on every machine.
const SCRIPT: &str = r#"
# What the program says, and which start of this script keeps it running.
log="$own/log"
turn="$own/turn"

# Starts the program again whenever it ends, as long as it is this one's turn.
keep() {
    trap '' HUP
    while [ "$(cat "$turn" 2>/dev/null)" = "$1" ]; do
        if [ "$(wc -c <"$log" 2>/dev/null || echo 0)" -gt 1000000 ]; then
            mv -f "$log" "$log.old"
        fi
        "$program" "$config" 2>>"$log"
        sleep 5
    done
}

start() {
    if "$program" status "$config" >/dev/null 2>&1; then
        echo "it runs already"
        return 0
    fi
    if [ ! -d "$own" ]; then
        echo "$own is not there: run \"$program\" prepare \"$config\" first" >&2
        return 1
    fi
    umask 022
    mine="$$ $(date +%s)"
    echo "$mine" >"$turn" || return 1
    # Let go of what this was started with, or a connection it was started
    # over would never end. Redirected any other way, some shells keep it.
    (
        exec </dev/null >/dev/null 2>&1
        keep "$mine"
    ) &
}

stop() {
    was=$(cat "$turn" 2>/dev/null)
    rm -f "$turn"
    "$program" end "$config" && return 0
    # It goes on, as while a newer one is tried, and so is kept running.
    [ -z "$was" ] || echo "$was" >"$turn"
    return 1
}

case "$1" in
start) start ;;
stop) stop ;;
restart) stop && start ;;
status) "$program" status "$config" ;;
*)
    echo "usage: $0 start|stop|restart|status" >&2
    exit 2
    ;;
esac
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(program: &str) -> Paths {
        Paths {
            own: "/var/lib/pub/own".into(),
            program: program.into(),
            config: "/opt/pub/files.toml".into(),
        }
    }

    #[test]
    fn a_unit_starts_the_program_once_its_folders_are_there() {
        let unit = unit(&paths("/opt/pub/kuri-pub-files")).unwrap();
        for line in [
            "RequiresMountsFor=\"/opt/pub\" \"/var/lib/pub\"",
            "ExecStart=\"/opt/pub/kuri-pub-files\" \"/opt/pub/files.toml\"",
            "Restart=always",
            "WantedBy=multi-user.target",
        ] {
            assert!(unit.lines().any(|l| l == line), "{line}: {unit}");
        }
    }

    #[test]
    fn a_path_either_would_read_otherwise_is_refused() {
        for (name, fine) in [
            ("My files (2)", true),
            ("é", true),
            ("it's", false),
            ("a\nb", false),
            ("100%", false),
            ("$HOME", false),
            ("a\\b", false),
            ("\"a\"", false),
            ("`a`", false),
        ] {
            let paths = paths(&format!("/opt/{name}/p"));
            assert_eq!(unit(&paths).is_ok(), fine, "{name}");
            assert_eq!(script(&paths).is_ok(), fine, "{name}");
        }
    }
}
