#!/bin/bash
set -euo pipefail
# Invoked only by build-native-appimage-runtime.py in an empty, verified
# amd64 work tree. Keep compile order independent of the host pkg-config,
# optional compression libraries, or auto-detected host CPU features.
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1762560000
toolchain="$PWD/x86-64--musl--stable-2026.08-1/bin/x86_64-linux"
cc="$toolchain-gcc"
flags=(-std=gnu11 -O2 -fPIE -fdata-sections -ffunction-sections -D_FILE_OFFSET_BITS=64 -ffile-prefix-map="$PWD"=/src)
fuse=fuse-3.15.0
squash=squashfuse-0.5.2
runtime=type2-runtime-dd6cebedcbddde9c82f89b011e8e1d40b6e43868
mimalloc=mimalloc-2.2.4
zlib=zlib-1.3.2
zstd=zstd-1.5.7/lib
# libfuse and squashfuse configure results for the pinned musl amd64 sysroot.
cat >"$fuse/fuse_config.h" <<'HEADER'
#define PACKAGE_VERSION "3.15.0"
#define HAVE_FORK 1
#define HAVE_FSTATAT 1
#define HAVE_OPENAT 1
#define HAVE_READLINKAT 1
#define HAVE_PIPE2 1
#define HAVE_SPLICE 1
#define HAVE_VMSPLICE 1
#define HAVE_POSIX_FALLOCATE 1
#define HAVE_FDATASYNC 1
#define HAVE_UTIMENSAT 1
#define HAVE_COPY_FILE_RANGE 1
#define HAVE_FALLOCATE 1
#define HAVE_SETXATTR 1
#define HAVE_ICONV 1
#define HAVE_STRUCT_STAT_ST_ATIM 1
HEADER
# musl build: no glibc symbol versioning.
touch "$fuse/libfuse_config.h"
cat >"$squash/config.h" <<'HEADER'
#define PACKAGE_NAME "squashfuse"
#define PACKAGE_STRING "squashfuse 0.5.2"
#define FUSE_USE_VERSION 32
#define HAVE_DECL_FUSE_CMDLINE_HELP 1
#define HAVE_DECL_FUSE_ADD_DIRENTRY 1
#define HAVE_DECL_FUSE_DAEMONIZE 1
#define HAVE_FUSE_LL_FORGET_OP_64T 1
#define HAVE_NEW_FUSE_UNMOUNT 1
#define HAVE_ASM_BYTEORDER_H 1
#define HAVE_LINUX_TYPES_LE16 1
#define HAVE_SYS_SYSMACROS_H 1
#define HAVE_ZLIB_H 1
#define HAVE_ZSTD_H 1
#define SQFS_MULTITHREADED 1
HEADER
(cd "$squash" && sh ./gen_swap.sh squashfs_fs.h)
ln -s "$squash" squashfuse
patch -d "$fuse" -p1 --fuzz=0 < "$runtime/patches/libfuse/mount.c.diff"
patch -d "$runtime" -p1 --fuzz=0 < "$1"

# libfuse's upstream Linux sources, static low-level API.
"$cc" "${flags[@]}" -I"$fuse" -I"$fuse/include" -DFUSE_USE_VERSION=312 \
  -D_REENTRANT -DHAVE_LIBFUSE_PRIVATE_CONFIG_H -fno-strict-aliasing \
  -c "$fuse"/lib/{fuse,fuse_loop,fuse_loop_mt,fuse_lowlevel,fuse_opt,fuse_signals,buffer,cuse_lowlevel,helper,modules/subdir,mount_util,fuse_log,compat,mount,modules/iconv}.c
"$cc" "${flags[@]}" -I"$fuse" -I"$fuse/include" -I"$zlib" -I"$zstd" \
  -c "$squash"/{swap,cache,table,dir,file,fs,decompress,xattr,hash,stack,traverse,util,nonstd-pread,nonstd-stat,cache_mt,fuseprivate,nonstd-makedev,nonstd-enoattr,stat,ll,ll_inode,nonstd-daemon}.c
"$cc" "${flags[@]}" -DMI_MALLOC_OVERRIDE -DNDEBUG -I"$mimalloc/include" -c "$mimalloc"/src/static.c
"$cc" "${flags[@]}" -c "$zlib"/{adler32,crc32,inffast,inflate,inftrees,uncompr,zutil}.c
"$cc" "${flags[@]}" -DZSTD_DISABLE_ASM -c "$zstd"/{common,decompress}/*.c
"$cc" "${flags[@]}" -Os -std=gnu99 -I. -I"$fuse" -I"$fuse/include" \
  '-DGIT_COMMIT="https://github.com/AppImage/type2-runtime/commit/dd6cebedcbddde9c82f89b011e8e1d40b6e43868 + Rel.AI fixed mount ID"' \
  -Wall -Werror -c "$runtime/src/runtime/runtime.c"
"$cc" -static-pie -Wl,--gc-sections -Wl,-z,relro,-z,now -T "$runtime/src/runtime/data_sections.ld" \
  ./*.o -o runtime-x86_64
"$toolchain-strip" --strip-debug --strip-unneeded runtime-x86_64
printf 'AI\002' | dd of=runtime-x86_64 bs=1 count=3 seek=8 conv=notrunc status=none
# No runtime execution or distribution by this build step.
