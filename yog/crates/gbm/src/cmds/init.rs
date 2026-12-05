use std::io;
use std::io::Write;

pub fn run(stdout: &mut impl Write) -> io::Result<()> {
    stdout.write_all(crate::cmds::ZSH_WRAPPER.as_bytes())
}
