export PATH := $(HOME)/.cargo/bin:$(PATH)

.PHONY: all build release pgo test test-scalar bench perft clippy clean viz

all: release

build:
	cargo build

# Embeds the net in nets/ (see build.rs); another net with EVALFILE=<path>.
# EXE=<path> also copies the binary there (OpenBench builds with `make -j EXE=... EVALFILE=...`).
release:
	cargo build --release
ifdef EXE
	cp target/release/aqueval$(if $(filter Windows_NT,$(OS)),.exe) $(EXE)
endif

# Release build guided by a profile, as in the published binaries (needs `rustup component add llvm-tools`).
pgo:
	./scripts/pgo.sh

test:
	cargo test --release

# NNUE with the scalar kernels, as on CPUs without AVX2.
test-scalar:
	AQUEVAL_NO_AVX2=1 cargo test --release

bench: release
	./target/release/aqueval bench

perft: release
	./target/release/aqueval perft 6

clippy:
	cargo clippy --all-targets -- -D warnings

viz:
	xdg-open tools/netviz/netviz.html

clean:
	cargo clean
