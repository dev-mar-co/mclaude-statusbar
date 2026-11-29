.PHONY: verify release bench

verify:
	sh scripts/verify.sh

release:
	cargo build --release --locked --offline

bench: release
	sh scripts/bench.sh
