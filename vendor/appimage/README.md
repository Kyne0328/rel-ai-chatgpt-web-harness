# Native AppImage runtime

Only the private amd64 native package uses this Type 2 derivative. It does
not change the Electron release, updater or feed.

The stock updater keeps an unversioned name such as `my-desktop.AppImage`.
The upstream runtime leaves both FUSE labels to the outer basename. Our
patch supplies the exact compiled release name for `subtype` and `fsname`,
and mounts the actual running file description at the original offset
with the read-only flag. The desktop still
checks the release-bound labels and layout independently. The labels are not
proof of the origin of an external update file. The patch also bounds the
upstream portable-directory formatter so it compiles with the pinned GCC
and `-Werror`; no warning is disabled.

Run `python3 scripts/build-native-appimage-runtime.py NEW_DIR` on Linux
amd64. To rebuild offline add `--inputs ARCHIVE_DIR`, with archives named
as in the [desktop crate runtime lock](../../crates/relai-desktop/packaging/linux/runtime-x86_64.json).
Never use a stock runtime under this receipt. The script checks every archive before extraction, builds in two clean
directories, and requires both outputs to match each other and the checked-in
pins. Bootlin's toolchain includes the musl 1.2.6 sysroot. Its complete
copyright text is copied unchanged from the source archive identified by
`bundledMuslNotice`. The low-level build uses upstream's libfuse patch,
the Linux amd64 feature selections, zstd and zlib decompression, and the
upstream linker script. No runtime is downloaded as a prebuilt executable.

The application version is part of the compiled label. For a release bump,
review the new manifest and regenerate the single-line C header as rendered
by the Python driver. In a disposable directory containing the independently
verified and extracted inputs, run `bash /absolute/path/to/build-runtime.sh
/absolute/path/to/relai-type2-runtime-20251108-mount-id.patch` with that
header in the upstream `src/runtime` directory. Verify an independent second
build, then review and update the mount name, header digest, runtime size and
digest, and lock digest in both Python scripts. Do not replace the installed
assertion with a match against the user-selected name. The canonical and
renamed files must both pass the full hosted mount, service, close and
unmount checks. Preserve the corresponding source archives, patches,
relinkable build recipe and dependency notices with any future distribution.


## Running file handoff

A direct exec of the pinned prefix reserves a read-only descriptor (1022)
beside the upstream mount root (1023). It opens /proc/self/exe before forking
and mounts that inode through /proc/self/fd/1022, not a second lookup by name.
The daemon records its own post-fork PID on the shared open file description;
this does not enable asynchronous notification. A root-only dynamic FUSE
attribute binds the launcher and daemon to the actual SquashFS descriptor,
which must also match the daemon's executable. The desktop checks the same
PID against the kernel descriptor owner and executable and sets close-on-exec
before starting its children. The launcher never overwrites an occupied 1022.
An alternate TARGET_APPIMAGE launch does not mint this handoff.

The desktop verifies the built-in prefix SHA-256 and pins the named outer
file, parent directory and SHA-512 of every byte including the embedded map.
Only the actual clean service shutdown result permits a one-shot recheck of
the original mount ID, live daemon and those bytes. Hosted smoke must also
observe that exact daemon exit by pidfd and that original mount ID disappear
after the app closes. A third launch uses only independent disposable
copies; substitution with identical bytes must revoke previously acquired
custody and still release the original mount. Neither the signed release
role nor the candidate's authorization (none) changes. This is not an installer
or authorization to replace the file. If any proof is absent, or the file or parent is unsuitable,
the app can remain usable but there is no update source. No public update
feed is consulted by this step. An update transaction still needs a separately
authenticated newer offer, final file revalidation after the old FUSE mount
drains, no-clobber installation and rollback/relaunch. These pins are not a
claim of authenticity for a modified distribution or an untrusted kernel.
