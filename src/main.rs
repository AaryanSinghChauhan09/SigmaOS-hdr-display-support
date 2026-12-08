#![forbid(unsafe_code)]
fn main() {
    let conns = hdr_display_support::connectors();
    if conns.is_empty() {
        println!("no DRM connectors found");
        return;
    }
    for (name, path) in &conns {
        match hdr_display_support::read_sysfs_edid(path) {
            Some(e) => println!("{name}: {}", hdr_display_support::summary(&e)),
            None => println!("{name}: no EDID (disconnected or unreadable)"),
        }
    }
}
