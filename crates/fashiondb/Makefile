# Beans pipeline (Rust port of beans/Makefile). Run from the repo root:
#   make -C crates/fashiondb pipeline-offline         # fixture JSON only (no network, no models)
#   make -C crates/fashiondb pipeline URLS=test_urls.txt
# Both run inside beans/ so relative data/ paths match the original layout.

.PHONY: pipeline pipeline-offline build help

BEANS_DIR ?= ../../beans
MANIFEST  ?= $(CURDIR)/Cargo.toml
FASHIONDB ?= cargo run -q --manifest-path $(MANIFEST) --
URLS      ?= test_urls.txt

help:
	@echo "Targets:"
	@echo "  pipeline URLS=<file|domain>  full scrape->distill->clean->filter->validate + manifest"
	@echo "  pipeline-offline             offline fixture through distill->validate + manifest"

pipeline:
	cd $(BEANS_DIR) && $(FASHIONDB) beans full $(URLS)

pipeline-offline:
	cd $(BEANS_DIR) && $(FASHIONDB) beans pipeline-offline
