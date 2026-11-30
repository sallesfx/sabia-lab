use std::cmp::Ordering;

/// Compares two strings using human-friendly numeric natural ordering.
///
/// Examples:
/// - `"01 - Intro"` < `"02 - Setup"` < `"10 - Deploy"`
/// - `"Aula 2"` < `"Aula 10"`
/// - `"1.2"` < `"1.10"`
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = 0;
    let mut bi = 0;
    let ab = a.as_bytes();
    let bb = b.as_bytes();

    while ai < ab.len() && bi < bb.len() {
        let a_is_digit = ab[ai].is_ascii_digit();
        let b_is_digit = bb[bi].is_ascii_digit();

        if a_is_digit && b_is_digit {
            let a_start = ai;
            while ai < ab.len() && ab[ai].is_ascii_digit() {
                ai += 1;
            }
            let b_start = bi;
            while bi < bb.len() && bb[bi].is_ascii_digit() {
                bi += 1;
            }

            let ord = compare_numeric_slices(&a[a_start..ai], &b[b_start..bi]);
            if ord != Ordering::Equal {
                return ord;
            }
        } else if !a_is_digit && !b_is_digit {
            let a_start = ai;
            while ai < ab.len() && !ab[ai].is_ascii_digit() {
                ai += 1;
            }
            let b_start = bi;
            while bi < bb.len() && !bb[bi].is_ascii_digit() {
                bi += 1;
            }

            let a_chunk = a[a_start..ai].to_lowercase();
            let b_chunk = b[b_start..bi].to_lowercase();
            let ord = a_chunk.cmp(&b_chunk);
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            return ab[ai].cmp(&bb[bi]);
        }
    }

    let len_ord = (ab.len() - ai).cmp(&(bb.len() - bi));
    if len_ord != Ordering::Equal {
        return len_ord;
    }

    a.cmp(b)
}

/// Compares two ASCII digit slices numerically without overflowing integers.
fn compare_numeric_slices(a: &str, b: &str) -> Ordering {
    let a_trimmed = a.trim_start_matches('0');
    let b_trimmed = b.trim_start_matches('0');

    match a_trimmed.len().cmp(&b_trimmed.len()) {
        Ordering::Equal => a_trimmed.cmp(b_trimmed),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_numeric_prefixes_naturally() {
        let mut items = vec![
            "10 - Arquitetura",
            "02 - Instalação",
            "01 - Introdução",
            "20 - Conclusão",
            "03 - Primeiros Passos",
        ];
        items.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            items,
            vec![
                "01 - Introdução",
                "02 - Instalação",
                "03 - Primeiros Passos",
                "10 - Arquitetura",
                "20 - Conclusão",
            ]
        );
    }

    #[test]
    fn sorts_embedded_numbers_and_versions() {
        let mut items = vec!["Aula 10", "Aula 2", "Aula 1", "Aula 11"];
        items.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(items, vec!["Aula 1", "Aula 2", "Aula 10", "Aula 11"]);

        let mut versions = vec!["1.10 - Extra", "1.2 - Base", "1.1 - Início"];
        versions.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            versions,
            vec!["1.1 - Início", "1.2 - Base", "1.10 - Extra"]
        );
    }

    #[test]
    fn handles_case_insensitivity_and_huge_numbers() {
        assert_eq!(
            natural_cmp("modulo 02", "Módulo 10"),
            Ordering::Less
        );
        assert_eq!(
            natural_cmp("aula 1", "Aula 1"),
            Ordering::Greater // deterministic tie-breaker on lowercase vs uppercase
        );
        assert_eq!(
            natural_cmp(
                "9999999999999999999999999",
                "10000000000000000000000000"
            ),
            Ordering::Less
        );
        assert_eq!(natural_cmp("007", "7"), Ordering::Less);
    }
}
