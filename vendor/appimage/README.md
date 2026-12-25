# Native AppImage runtime

Only the private amd64 native package uses this Type 2 derivative. It does
not change the Electron release, updater or feed.

The stock updater keeps an unversioned name such as `my-desktop.AppImage`.
The upstream runtime leaves both FUSE labels to the outer basename. Our
patch supplies the exact compiled release name for `subtype` and `fsname`,
but keeps the real archive path, offset and read-only flag. The desktop still
checks the release-bound labels and layout independently. The labels are not
proof of the origin of an external update file. The patch also bounds the
upstream portable-directory formatter so it compiles with the pinned GCC
and `-Werror`; no warning is disabled.

Run `python3 scripts/build-native-appimage-runtime.py NEW_DIR` on Linux
amd64. To rebuild offline add `--inputs ARCHIVE_DIR`, with archives named
as in `runtime-x86_64.json`. Never use a stock runtime under this receipt.
The script checks every archive before extraction, builds in two clean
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
