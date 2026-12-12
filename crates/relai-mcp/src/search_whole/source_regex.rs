//! The two stock text dialects are not interchangeable. Match only a line
//! already read by the admitted Rust backend; neither engine receives a path.
use super::{BACKEND_UNAVAILABLE, REFUSED};
use std::{ffi::CString, mem::MaybeUninit, ptr};

pub(super) const INVALID_GIT: &str = "INVALID_GIT_SEARCH_PATTERN";
pub(super) const INVALID_JS: &str = "INVALID_FILESYSTEM_SEARCH_PATTERN";

pub(super) struct SourceRegex(Engine);

enum Engine {
    Git {
        // The expressions must drop before the per-thread locale is restored.
        expressions: Vec<Extended>,
        _locale: GitLocale,
        scratch: Vec<u8>,
    },
    Filesystem {
        expression: regress::Regex,
        scratch: Vec<u16>,
    },
}

impl SourceRegex {
    pub(super) fn compile(
        pattern: &str,
        git: bool,
        ignore_case: bool,
    ) -> Result<Self, &'static str> {
        if git {
            // As in git grep -E, a newline in -e separates alternatives.
            let locale = GitLocale::enter()?;
            let expressions = pattern
                .split('\n')
                .map(|part| Extended::compile(part, ignore_case))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Self(Engine::Git {
                expressions,
                _locale: locale,
                scratch: Vec::new(),
            }));
        }
        // The filesystem collector uses new RegExp(pattern, ignoreCase ? 'i' : ''):
        // no Unicode flag. Compile and match UTF-16 *units*, including surrogate pairs.
        let flags = regress::Flags {
            icase: ignore_case,
            ..Default::default()
        };
        let expression = regress::Regex::from_unicode(pattern.encode_utf16().map(u32::from), flags)
            .map_err(|_| INVALID_JS)?;
        Ok(Self(Engine::Filesystem {
            expression,
            scratch: Vec::new(),
        }))
    }

    pub(super) fn matches(&mut self, line: &str) -> Result<bool, &'static str> {
        match &mut self.0 {
            Engine::Filesystem {
                expression,
                scratch,
            } => {
                scratch.clear();
                scratch.extend(line.encode_utf16());
                Ok(expression.find_from_ucs2(scratch, 0).next().is_some())
            }
            Engine::Git {
                expressions,
                scratch,
                ..
            } => {
                scratch.clear();
                scratch.extend_from_slice(line.as_bytes());
                scratch.push(0);
                for expression in expressions {
                    // SAFETY: the expression was initialized by regcomp. The
                    // admitted text is NUL-free and scratch has a terminator.
                    // REG_NOSUB requires no result array.
                    let status = unsafe {
                        libc::regexec(
                            &*expression.0,
                            scratch.as_ptr().cast(),
                            0,
                            ptr::null_mut(),
                            0,
                        )
                    };
                    match status {
                        0 => return Ok(true),
                        libc::REG_NOMATCH => (),
                        _ => return Err(BACKEND_UNAVAILABLE),
                    }
                }
                Ok(false)
            }
        }
    }
}

struct Extended(Box<libc::regex_t>);

impl Extended {
    fn compile(pattern: &str, ignore_case: bool) -> Result<Self, &'static str> {
        let bytes = CString::new(pattern).map_err(|_| REFUSED)?;
        let flags = libc::REG_EXTENDED
            | libc::REG_NOSUB
            | libc::REG_NEWLINE
            | if ignore_case { libc::REG_ICASE } else { 0 };
        let mut storage = Box::new(MaybeUninit::<libc::regex_t>::uninit());
        // SAFETY: storage is private and correctly aligned. regcomp initializes
        // it on success; no regex_t is read or regfree'd on an error.
        match unsafe { libc::regcomp(storage.as_mut_ptr(), bytes.as_ptr(), flags) } {
            // SAFETY: zero is the successful initialization result.
            0 => Ok(Self(unsafe { storage.assume_init() })),
            libc::REG_ESPACE => Err(BACKEND_UNAVAILABLE),
            _ => Err(INVALID_GIT),
        }
    }
}

impl Drop for Extended {
    fn drop(&mut self) {
        // SAFETY: exactly one owner of this successfully compiled expression.
        unsafe { libc::regfree(&mut *self.0) }
    }
}

// Never mutate the process-wide locale. Each parallel query compiles, runs
// and drops its POSIX expression in the same worker under Linux C.UTF-8.
struct GitLocale {
    active: libc::locale_t,
    previous: libc::locale_t,
}

impl GitLocale {
    fn enter() -> Result<Self, &'static str> {
        // SAFETY: static C string, supported category mask and no base locale.
        let active = unsafe {
            libc::newlocale(
                libc::LC_CTYPE_MASK | libc::LC_COLLATE_MASK,
                c"C.UTF-8".as_ptr(),
                ptr::null_mut(),
            )
        };
        if active.is_null() {
            return Err(BACKEND_UNAVAILABLE);
        }
        // SAFETY: active is an owned, live locale. uselocale affects this thread only.
        let previous = unsafe { libc::uselocale(active) };
        if previous.is_null() {
            // SAFETY: the failed uselocale did not adopt active.
            unsafe { libc::freelocale(active) };
            return Err(BACKEND_UNAVAILABLE);
        }
        Ok(Self { active, previous })
    }
}

impl Drop for GitLocale {
    fn drop(&mut self) {
        // SAFETY: raw locale_t makes the guard thread-bound. Restore the live
        // previous locale before freeing ours; never free a still-active one.
        unsafe {
            if libc::uselocale(self.previous) == self.active {
                libc::freelocale(self.active);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_source_dialects_match_the_stock_git_and_plain_results() {
        let corpus = [
            "alpha alpha",
            "alpha beta",
            "foofoo",
            "foobar",
            "barfoo",
            "42",
        ];
        let rows = |pattern, git| {
            let mut r = SourceRegex::compile(pattern, git, false)?;
            Ok::<_, &'static str>(
                corpus
                    .iter()
                    .enumerate()
                    .filter_map(|(n, line)| r.matches(line).unwrap().then_some(n + 1))
                    .collect::<Vec<_>>(),
            )
        };
        for (pattern, expected) in [
            (r"foo(?=bar)", vec![4]),
            (r"foo(?!bar)", vec![3, 5]),
            (r"(?<=bar)foo", vec![5]),
        ] {
            assert_eq!(rows(pattern, false).unwrap(), expected);
            assert_eq!(rows(pattern, true), Err(INVALID_GIT));
        }
        for git in [false, true] {
            assert_eq!(rows(r"^(alpha) \1$", git).unwrap(), [1]);
            assert_eq!(rows(r"^(foo)\1$", git).unwrap(), [3]);
            assert_eq!(
                rows(r"[", git),
                Err(if git { INVALID_GIT } else { INVALID_JS })
            );
            assert!(
                SourceRegex::compile("^café$", git, true)
                    .unwrap()
                    .matches("CAFÉ")
                    .unwrap()
            );
        }
        assert_eq!(rows(r"^\d+$", false).unwrap(), [6]);
        assert!(rows(r"^\d+$", true).unwrap().is_empty());
        assert_eq!(rows(r"^[[:digit:]]+$", true).unwrap(), [6]);
        assert!(rows(r"^[[:digit:]]+$", false).unwrap().is_empty());
        assert!(
            !SourceRegex::compile("^.$", false, false)
                .unwrap()
                .matches("😀")
                .unwrap()
        );
        assert!(
            SourceRegex::compile("^..$", false, false)
                .unwrap()
                .matches("😀")
                .unwrap()
        );
        assert!(
            SourceRegex::compile("^😀$", false, false)
                .unwrap()
                .matches("😀")
                .unwrap()
        );
    }
}
