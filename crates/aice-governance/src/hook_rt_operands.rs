use crate::hook_rt_script_io::extract_python_node_operands;

fn join_dir_file(dir: &str, src: &str) -> String {
    let base = src.rsplit(['/', '\\']).next().unwrap_or(src);
    if dir.ends_with('/') { format!("{dir}{base}") } else { format!("{dir}/{base}") }
}

fn extract_cp_mv_install(cmd: &str, args: &[String], w_paths: &mut Vec<String>) {
    let (mut target_dir, mut dir_mode, mut past_dd, mut i) = (None::<String>, false, false, 0usize);
    let mut pos = Vec::new();
    while i < args.len() {
        let a = &args[i];
        if !past_dd && a == "--" { past_dd = true; i += 1; continue; }
        if !past_dd && a.starts_with('-') && a != "-" {
            if a == "--target-directory" {
                if let Some(d) = args.get(i + 1) { target_dir = Some(d.clone()); }
                i += 2; continue;
            }
            if let Some(d) = a.strip_prefix("--target-directory=") {
                target_dir = Some(d.to_string());
                i += 1; continue;
            }
            if cmd == "install" && a == "--directory" {
                dir_mode = true; i += 1; continue;
            }
            if a.starts_with("--") {
                let takes_val = match cmd {
                    "install" => matches!(
                        a.as_str(),
                        "--group" | "--mode" | "--owner" | "--suffix" | "--context" | "--strip-program"
                    ),
                    _ => a == "--suffix",
                };
                i += if takes_val { 2 } else { 1 };
                continue;
            }
            let (mut takes_next, mut consumed_t) = (false, false);
            let short = &a[1..];
            for (off, ch) in short.char_indices() {
                let rest = &short[off + ch.len_utf8()..];
                if ch == 't' {
                    if !rest.is_empty() {
                        target_dir = Some(rest.to_string());
                    } else {
                        if let Some(d) = args.get(i + 1) { target_dir = Some(d.clone()); }
                        takes_next = true;
                    }
                    consumed_t = true;
                    break;
                }
                if cmd == "install" && ch == 'd' { dir_mode = true; continue; }
                let val_ch = if cmd == "install" {
                    matches!(ch, 'g' | 'm' | 'o' | 'S' | 'Z')
                } else {
                    ch == 'S'
                };
                if val_ch {
                    if rest.is_empty() { takes_next = true; }
                    break;
                }
            }
            let _ = consumed_t;
            i += if takes_next { 2 } else { 1 };
            continue;
        }
        pos.push(a.clone());
        i += 1;
    }
    if cmd == "install" && dir_mode {
        w_paths.extend(pos);
        return;
    }
    if let Some(dir) = target_dir {
        if cmd == "mv" { w_paths.extend(pos.iter().cloned()); }
        if pos.is_empty() {
            w_paths.push(dir);
        } else {
            for src in &pos { w_paths.push(join_dir_file(&dir, src)); }
        }
        return;
    }
    if pos.len() >= 2 {
        if cmd == "mv" { w_paths.extend(pos); } else if let Some(dst) = pos.last() { w_paths.push(dst.clone()); }
    }
}

fn extract_rm(args: &[String], w_paths: &mut Vec<String>) {
    let mut past_dd = false;
    for a in args {
        if !past_dd && a == "--" { past_dd = true; continue; }
        if !past_dd && a.starts_with('-') && a != "-" { continue; }
        w_paths.push(a.clone());
    }
}

fn extract_dd(args: &[String], w_paths: &mut Vec<String>) {
    for a in args {
        if let Some(val) = a.strip_prefix("of=") && !val.is_empty() && val != "/dev/null" {
            w_paths.push(val.to_string());
        }
    }
}

fn extract_truncate(args: &[String], w_paths: &mut Vec<String>) {
    let (mut past_dd, mut i) = (false, 0usize);
    while i < args.len() {
        let a = &args[i];
        if !past_dd && a == "--" { past_dd = true; i += 1; continue; }
        if !past_dd && a.starts_with('-') && a != "-" {
            i += if matches!(a.as_str(), "-s" | "--size" | "-r" | "--reference") { 2 } else { 1 };
            continue;
        }
        w_paths.push(a.clone());
        i += 1;
    }
}

fn extract_perl_inplace(args: &[String], w_paths: &mut Vec<String>) {
    let (mut in_place, mut past_dd, mut i) = (false, false, 0usize);
    let mut pos = Vec::new();
    while i < args.len() {
        let a = &args[i];
        if !past_dd && a == "--" { past_dd = true; i += 1; continue; }
        if !past_dd && a.starts_with('-') && a != "-" {
            if a.starts_with("--in-place") { in_place = true; i += 1; continue; }
            if matches!(a.as_str(), "-e" | "-E" | "-I" | "-M" | "-m" | "-x") { i += 2; continue; }
            if !a.starts_with("--") {
                let mut skip_next = false;
                for ch in a[1..].chars() {
                    if ch == 'i' { in_place = true; break; }
                    if matches!(ch, 'e' | 'E') { skip_next = true; break; }
                }
                i += if skip_next { 2 } else { 1 };
                continue;
            }
            i += 1; continue;
        }
        pos.push(a.clone());
        i += 1;
    }
    if in_place { w_paths.extend(pos); }
}

pub(crate) fn extract_operands(
    cmd: &str,
    args: &[String],
    read_redirs: &[String],
    write_redirs: &[String],
    is_piped: bool,
) -> (Vec<String>, Vec<String>) {
    let mut r_paths = read_redirs.to_vec();
    let mut w_paths = write_redirs.to_vec();
    match cmd {
        "cd" => {
            for a in args {
                if !matches!(a.as_str(), "--" | "-P" | "-L" | "-e" | "-@") {
                    return (vec![a.clone()], w_paths);
                }
            }
            return (vec!["~".to_string()], w_paths);
        }
        "tee" => {
            for a in args {
                if a != "--" && !(a.starts_with('-') && a != "-") { w_paths.push(a.clone()); }
            }
            return (Vec::new(), w_paths);
        }
        "cp" | "mv" | "install" => { extract_cp_mv_install(cmd, args, &mut w_paths); return (r_paths, w_paths); }
        "rm" => { extract_rm(args, &mut w_paths); return (r_paths, w_paths); }
        "dd" => { extract_dd(args, &mut w_paths); return (r_paths, w_paths); }
        "truncate" => { extract_truncate(args, &mut w_paths); return (r_paths, w_paths); }
        "perl" => { extract_perl_inplace(args, &mut w_paths); return (r_paths, w_paths); }
        "find" => {
            let mut i = 0;
            while i < args.len() {
                let a = &args[i];
                if matches!(a.as_str(), "-H" | "-L" | "-P") || a.starts_with("-O") { i += 1; continue; }
                if a == "-D" { i += 2; continue; }
                break;
            }
            while i < args.len() {
                let a = &args[i];
                if a.starts_with('-') || matches!(a.as_str(), "(" | ")" | "!" | ",") { break; }
                r_paths.push(a.clone());
                i += 1;
            }
            if r_paths.is_empty() { r_paths.push(".".to_string()); }
            return (r_paths, w_paths);
        }
        "cat" | "head" | "tail" | "nl" => {
            let mut skip = false;
            for a in args {
                if skip { skip = false; continue; }
                if matches!(cmd, "head" | "tail") && matches!(a.as_str(), "-n" | "-c" | "--lines" | "--bytes") {
                    skip = true; continue;
                }
                if cmd == "nl" && matches!(a.as_str(), "-b" | "-d" | "-f" | "-h" | "-i" | "-l" | "-n" | "-s" | "-v" | "-w") {
                    skip = true; continue;
                }
                if a == "--" || (a.starts_with('-') && a != "-") { continue; }
                if a != "-" { r_paths.push(a.clone()); }
            }
            return (r_paths, w_paths);
        }
        "python" | "python3" | "node" => {
            extract_python_node_operands(args, &mut r_paths, &mut w_paths);
            return (r_paths, w_paths);
        }
        _ => {}
    }
    const VAL_FLAGS: &[&str] = &[
        "-e", "-f", "-m", "-A", "-B", "-C", "-g", "-t", "--file", "--regexp", "--glob",
        "--type", "--max-count", "--context", "--exclude", "--include", "--exclude-dir", "--include-dir",
    ];
    let (mut has_expr, mut skip, mut pos, mut in_place) = (false, false, Vec::new(), false);
    for a in args {
        if skip { skip = false; continue; }
        if cmd == "sed" && a.starts_with("--in-place") {
            in_place = true; continue;
        }
        if cmd == "sed" && a.starts_with('-') && !a.starts_with("--") && a != "-" {
            let short = &a[1..];
            for (off, ch) in short.char_indices() {
                let rest = &short[off + ch.len_utf8()..];
                if ch == 'i' {
                    in_place = true;
                    break;
                }
                if matches!(ch, 'e' | 'f') {
                    has_expr = true;
                    if rest.is_empty() { skip = true; }
                    break;
                }
            }
            continue;
        }
        if cmd == "awk" && a == "-i" { skip = true; in_place = true; continue; }
        if matches!(a.as_str(), "-e" | "-f" | "--regexp" | "--file") { has_expr = true; skip = true; continue; }
        if VAL_FLAGS.contains(&a.as_str()) || (cmd == "awk" && matches!(a.as_str(), "-F" | "-v")) {
            skip = true; continue;
        }
        if a.starts_with('-') && a != "-" {
            if matches!(cmd, "sed" | "grep" | "rg")
                && (a.starts_with("-e") || a.starts_with("-f") || a.starts_with("--regexp=") || a.starts_with("--file="))
            {
                has_expr = true;
            }
            continue;
        }
        pos.push(a.clone());
    }
    let slice = if has_expr || pos.is_empty() { &pos[..] } else { &pos[1..] };
    let files: Vec<String> = slice.iter().filter(|p| p.as_str() != "-").cloned().collect();
    if in_place { w_paths.extend(files); } else { r_paths.extend(files); }
    if r_paths.is_empty() && !in_place && matches!(cmd, "grep" | "rg") && !is_piped {
        r_paths.push(".".to_string());
    }
    (r_paths, w_paths)
}
