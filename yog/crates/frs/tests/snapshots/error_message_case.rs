#[error("could not load {path}")]
struct LoadError;

enum Failure {
    #[error(r#"échec {}"#, .0)]
    Failed(String),
    #[error(transparent)]
    Other(Other),
    #[error("{0} failed")]
    Dynamic(String),
}

fn run() {
    report!("rustfmt failed");
    rootcause::bail!("missing {}", "field");
    anyhow::anyhow!(format!("invalid {id}"));
    call().context("unexpected error");
    call().with_context(|| format!("failed to load {path}"));
    parser.expect("let");
    report!("\x66ailed");
    report!("Already uppercase");
    report!("123 failed");
    report!("!failed");
    report!("");
    report!(dynamic);
    warn!("unrelated log");
}
