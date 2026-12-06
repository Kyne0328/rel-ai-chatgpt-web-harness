// Build-time recipe; no runtime I/O, task records or application dependencies.
#[derive(Clone, Copy)]
enum Retained { Completed, Inactive, Failed, Cancelled }
impl Retained {
    const ALL: [Self; 4] = [Self::Completed, Self::Inactive, Self::Failed, Self::Cancelled];
    const fn key(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Inactive => "inactive",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
    // "special" is recorded effective stale on completed, otherwise the exact
    // released raw validation === "failed". The renderer still owns that read.
    const fn membership(self, special: bool) -> u8 {
        const ATTENTION: u8 = 1 << 1;
        const COMPLETED: u8 = 1 << 2;
        const ENDED: u8 = 1 << 3;
        let attention = special || matches!(self, Self::Failed);
        let completed = matches!(self, Self::Completed);
        let ended = matches!(self, Self::Failed | Self::Cancelled) && !attention;
        (if attention { ATTENTION } else { 0 })
            | (if completed { COMPLETED } else { 0 })
            | (if ended { ENDED } else { 0 })
    }
}
fn main() {
    print!("{{\"schemaVersion\":1,\"filters\":[\"open\",\"attention\",\"completed\",\"ended\"],\"rows\":[");
    for (index, row) in Retained::ALL.into_iter().enumerate() {
        if index > 0 { print!(","); }
        print!("[\"{}\",{},{}]", row.key(), row.membership(false), row.membership(true));
    }
    println!("]}}");
}
