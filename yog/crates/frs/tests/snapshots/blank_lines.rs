use crate::Alpha;
use crate::Beta;
#[cfg(test)]
mod tests;
mod utilities;

use crate::Gamma; // Keep attached.
// Public API.
pub mod api {
    use super::Alpha;
    mod inner {}
}

fn assertions() {
    let value = read();
    assert_eq!(
        value, // Actual
        expected()
    );
    assert!(value > 0);
    debug_assert_ne!(
        value, // Actual
        2
    );
    insta::assert_snapshot!(value);

    assert_eq!(value, 1);
    assert!(ready())
}

fn assertion_groups() {
    let actual = read();
    let expected = 42; // Keep attached.
    // Check the result.
    assert_eq!(actual, expected);
    assert_that!(actual, eq(expected));
    update();
    debug_assert!(ready());
    record();
    insta::assert_snapshot!(actual);
}

fn after_assertion() {
    assert!(
        ready() // Check readiness.
    );
    log!();
}

fn local() {
    use crate::Alpha;
    mod inner {}
}

const X: i32 = {
    let x = 1;
    x
};

fn run() -> i32 {
    let x = X;
    x
}

fn braced() -> i32 {
    let value = X;
    identity! { value }
}

fn parenthesized() -> i32 {
    let value = X;
    identity!(value)
}

fn terminated() {
    let value = X;
    log! { value };
}

impl Example {
    async fn run(&self) -> Option<i32> {
        let x = 1;
        let y = 2;
        // Check the input.
        if x > y {
            return None;
        } else if x == y {
            return Some(x);
        }
        if y == 0 {
            return None;
        }
        let candidate = self
            .lookup(x, y)
            .await;
        let Some(value) = candidate else {
            return None;
        };
        let result = match value {
            1 => x,

            2 => y,
            3 => {
                log(value);
                x + y
            }
            _ => 0,
        };
        log(result); // Keep attached.
        Some(result)
    }
}

trait Example {
    fn run(&self) -> i32 {
        let value = 5;
        for item in self.items() {
            log(item);
        }
        while self.ready() {
            step();
        }
        let result = loop {
            break value;
        };
        let transform = |x| {
            let y = x + 1;
            y
        };
        let output = transform(result);
        return output;
    }

    fn unchanged(&self) -> i32 {
        let value = 1;
        value
    }
}
