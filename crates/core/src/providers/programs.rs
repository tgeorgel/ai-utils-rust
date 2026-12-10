//! The jq programs the compiled providers share, vendor-neutral: each is
//! one `jq` invocation of a provider file, composed from [`jq`]'s parts
//! (`tests/jq_diff.rs` checks every composition against jq 1.7.1).

use super::jq::{self, Emit, Error, Opts, Run, Value};

/// `jq OPTS PROGRAM FILE` on the file's bytes; `None` (unreadable) is
/// jq's status 2 with no output.
pub fn jq_file<F>(bytes: Option<&[u8]>, opts: Opts, program: F) -> Run
where
    F: FnMut(&Value, &mut Emit<'_>) -> Result<(), Error>,
{
    match bytes {
        Some(b) => jq::run(b, opts, program),
        None => Run {
            stdout: Vec::new(),
            status: 2,
        },
    }
}

/// `.FIELD // empty`
pub fn field_or_empty(field: &str) -> impl FnMut(&Value, &mut Emit<'_>) -> Result<(), Error> {
    move |doc, out| {
        if let Some(v) = jq::first_truthy(doc, &[&[field]])? {
            out.value(v);
        }
        Ok(())
    }
}

/// `.FIELD // "DEFAULT"`
pub fn field_or<'a>(
    field: &'a str,
    default: &'a str,
) -> impl FnMut(&Value, &mut Emit<'_>) -> Result<(), Error> + 'a {
    move |doc, out| {
        match jq::first_truthy(doc, &[&[field]])? {
            Some(v) => out.value(v),
            None => out.string(default),
        }
        Ok(())
    }
}

/// `.F1 // .F2 // … // "DEFAULT"`
pub fn fields_or<'a>(
    fields: &'a [&'a str],
    default: &'a str,
) -> impl FnMut(&Value, &mut Emit<'_>) -> Result<(), Error> + 'a {
    let paths: Vec<&[&str]> = fields.iter().map(std::slice::from_ref).collect();
    move |doc, out| {
        match jq::first_truthy(doc, &paths)? {
            Some(v) => out.value(v),
            None => out.string(default),
        }
        Ok(())
    }
}

/// `jq -e '(.modelUsage // empty) | length > 0'`
pub fn usage_check(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    if let Some(m) = jq::first_truthy(doc, &[&["modelUsage"]])? {
        out.value(&Value::Bool(jq::length(m)? > 0.0));
    }
    Ok(())
}

/// `.modelUsage | to_entries[] | "| \(.key) | <cols> | $\(cost) |"`, each
/// column `\(.value.A // .value.B // "n/a")`.
pub fn usage_rows(columns: &[[&str; 2]]) -> impl FnMut(&Value, &mut Emit<'_>) -> Result<(), Error> {
    let cell = |v: &Value, [a, b]: [&str; 2]| -> Result<String, Error> {
        Ok(jq::first_truthy(v, &[&[a], &[b]])?.map_or_else(|| "n/a".to_owned(), jq::interp))
    };
    move |doc, out| {
        let usage = jq::get(doc, "modelUsage")?.unwrap_or(&Value::Null);
        for (key, value) in jq::to_entries(usage)? {
            let mut row = format!("| {} |", jq::interp(&key));
            for col in columns {
                row += &format!(" {} |", cell(value, *col)?);
            }
            row += &format!(" ${} |", cell(value, ["costUSD", "cost_usd"])?);
            out.string(&row);
        }
        Ok(())
    }
}

/// `$(…)` of some output: NUL bytes dropped, trailing newlines removed.
pub fn subst(out: &[u8]) -> Vec<u8> {
    let mut b: Vec<u8> = out.iter().copied().filter(|&c| c != 0).collect();
    while b.last() == Some(&b'\n') {
        b.pop();
    }
    b
}

/// `$(jq … || echo 'n/a')`: the fallback follows whatever jq printed.
pub fn or_na(mut run: Run) -> Vec<u8> {
    if run.status != 0 {
        run.stdout.extend_from_slice(b"n/a\n");
    }
    subst(&run.stdout)
}
