#!/usr/bin/env bash
# Fetches Valve's GameNetworkingSockets, builds it and `gns/gns.cpp` in the directory $1, and
# leaves the program there as `gns`. Needs git, cmake, ninja, a C++20 compiler, and the headers of
# OpenSSL and protobuf (libssl-dev, libprotobuf-dev and protobuf-compiler on Debian and Ubuntu).
set -euo pipefail
here=$(dirname "$(realpath "$0")")
mkdir -p "$1"
cd "$1"
# v1.6.1
commit=d534c19aa760df3fb75fd20db13ba1932b8a5463
if [ ! -d library ]; then
  git init -q library
  git -C library fetch -q --depth 1 https://github.com/ValveSoftware/GameNetworkingSockets "$commit"
  git -C library checkout -q FETCH_HEAD
fi
cmake -S library -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DBUILD_EXAMPLES=OFF -DBUILD_TESTS=OFF
ninja -C build
c++ -std=c++20 -O2 -Wall -Wextra -DSTEAMNETWORKINGSOCKETS_OPENSOURCE -I library/include \
  "$here/../gns/gns.cpp" -o gns -L build/bin -lGameNetworkingSockets -Wl,-rpath,"$PWD/build/bin"
