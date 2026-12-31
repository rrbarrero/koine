# Crates the pure domain must never depend on (see the architecture rules).
FORBIDDEN_DOMAIN_DEPS := tokio rmcp rumqttc reqwest axum hyper rusqlite sqlx

.PHONY: koined-bin css check-css check fmt clippy test test-tmux smoke-koined check-deps check-public shellcheck dev-certs dev-up dev-down dev-logs test-prompts test-e2e deploy update deploy-logs admin-password reset-totp push-key

check: fmt clippy test check-deps

# The admin panel's stylesheet (Tailwind + Basecoat, no Node): edit
# crates/koined/web/src/app.css or the panel's classes, then run make css.
css:
	sh scripts/tailwind.sh

check-css:
	sh scripts/tailwind.sh --check

fmt:
	cargo fmt --check

clippy:
	cargo clippy --all-targets -- -D warnings

test:
	cargo test --locked

# The launcher's tmux adapter against a real tmux, each test on its own
# server (tmux -L), never the user's. Needs tmux.
# In two locales: a launcher or a bridge may start without one.
test-tmux:
	LC_ALL=C.UTF-8 cargo test --locked -p koine --lib adapters::tmux::tests::real -- --ignored --test-threads=1
	LC_ALL=C cargo test --locked -p koine --lib adapters::tmux::tests::real -- --ignored --test-threads=1
	env -u LC_ALL -u LC_CTYPE -u LANG cargo test --locked -p koine --lib adapters::tmux::tests::real -- --ignored --test-threads=1

# koined built together with koine, as the release builds it (one cargo
# invocation unifies their features), must still start.
smoke-koined:
	cargo build --locked -p koine -p koined
	sh scripts/smoke-koined.sh "$${CARGO_TARGET_DIR:-target}/debug/koined"

check-deps:
	@deps="$$(cargo tree -p koine-protocol -e normal --prefix none | cut -d' ' -f1 | sort -u)"; \
	bad=""; \
	for crate in $(FORBIDDEN_DOMAIN_DEPS); do \
		if printf '%s\n' "$$deps" | grep -qx "$$crate"; then bad="$$bad $$crate"; fi; \
	done; \
	if [ -n "$$bad" ]; then echo "koine-protocol must not depend on:$$bad"; exit 1; fi; \
	echo "koine-protocol: dependency rule OK"
	@bad="$$(grep -rnE '^\s*use (crate::(app|adapters|config)|tokio|axum|rusqlite|rumqttc|reqwest|async_trait)' crates/koined/src/domain || true)"; \
	if [ -n "$$bad" ]; then echo "koined domain must stay pure:"; echo "$$bad"; exit 1; fi; \
	echo "koined domain: dependency rule OK"

# No e-mail addresses, home directories or private patterns in the repo.
check-public:
	sh scripts/check-public.sh

SHELL_SCRIPTS := deploy/scripts/init-secrets.sh deploy/scripts/set-push-key.sh deploy/scripts/deploy.sh deploy/rustfs/init.sh scripts/check-public.sh scripts/ci-changes.sh scripts/smoke-koined.sh scripts/test-e2e-gitea.sh scripts/tailwind.sh scripts/panel-week/start.sh

shellcheck:
	@if command -v shellcheck >/dev/null; then shellcheck $(SHELL_SCRIPTS); \
	else docker run --rm -v "$$PWD:/mnt" -w /mnt koalaman/shellcheck:stable $(SHELL_SCRIPTS); fi

COMPOSE_DEV := docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.dev.yml --env-file deploy/dev.env

# E2E_IMAGES=prebuilt (CI): koined's image from a static binary built here
# with cargo zigbuild, not compiled inside Docker; see
# deploy/docker-compose.prebuilt.yml.
E2E_IMAGES ?= source
KOINED_ARCH := $(if $(filter x86_64 amd64,$(shell uname -m)),amd64,arm64)
KOINED_MUSL := $(if $(filter amd64,$(KOINED_ARCH)),x86_64,aarch64)-unknown-linux-musl
ifeq ($(E2E_IMAGES),prebuilt)
COMPOSE_DEV += -f deploy/docker-compose.prebuilt.yml
DEV_UP_NEEDS := koined-bin
endif

# The static koined of the prebuilt image, where Dockerfile.release takes
# it from (deploy/.koined-bin/<arch>/koined). Needs zig and cargo-zigbuild.
koined-bin:
	cargo zigbuild --release --locked -p koined --target $(KOINED_MUSL)
	mkdir -p deploy/.koined-bin/$(KOINED_ARCH)
	cp "$${CARGO_TARGET_DIR:-target}/$(KOINED_MUSL)/release/koined" deploy/.koined-bin/$(KOINED_ARCH)/koined

dev-certs:
	cargo run --quiet -p koine-e2e --bin gen-dev-certs -- deploy/.dev-certs

dev-up: dev-certs $(DEV_UP_NEEDS)
ifeq ($(DEV_BUILD_NETWORK),host)
	bash -o pipefail -c '$(COMPOSE_DEV) build --print | docker buildx bake -f - -f deploy/docker-bake.ci.hcl --allow=network.host --load'
	$(COMPOSE_DEV) up -d --no-build --wait
else
	$(COMPOSE_DEV) up -d --build --wait
endif

dev-down:
	$(COMPOSE_DEV) down -v

dev-logs:
	$(COMPOSE_DEV) logs --no-color --tail 300

# The suites' namespaces are deleted afterwards, whatever the result; the
# volume stays. On a stack thrown away afterwards (CI, koine-check),
# KOINE_E2E_CLEANUP=one deletes only one, to keep deleting tested.
# A pretend Antigravity in a real tmux, with a real launcher, bridge and
# koined: needs tmux and python3.
test-prompts: dev-up
	cargo build --locked -p koine
	cargo test --locked -p koine-e2e --test prompts -- --ignored --nocapture

test-e2e: dev-up
	cargo build --locked -p koine
	status=0; \
	cargo test --locked -p koine-e2e --test configure -- --ignored --nocapture || status=$$?; \
	if [ $$status -eq 0 ]; then \
		cargo test --locked -p koine-e2e --test wizard -- --ignored --test-threads=1 || status=$$?; \
	fi; \
	if [ $$status -eq 0 ]; then \
		cargo test --locked -p koine-e2e --test e2e -- --ignored --test-threads=1 || status=$$?; \
	fi; \
	if [ $$status -eq 0 ]; then \
		cargo test --locked -p koine-e2e --test prompts -- --ignored --nocapture || status=$$?; \
	fi; \
	if [ $$status -eq 0 ]; then \
		cargo test --locked -p koine-e2e --test frequent -- --ignored --nocapture || status=$$?; \
	fi; \
	cargo test --locked -p koine-e2e --test cleanup -- --ignored --nocapture || [ $$status -ne 0 ] || status=1; \
	exit $$status

# Production, on the server. First time: make deploy DOMAIN=bus.example.com EMAIL=you@example.com
# Later runs remember both. update pulls the latest main and redeploys.
COMPOSE_PROD := docker compose -f deploy/docker-compose.yml --env-file deploy/.env

deploy:
	sh deploy/scripts/deploy.sh $(if $(DOMAIN),--domain '$(DOMAIN)') $(if $(EMAIL),--email '$(EMAIL)')

update:
	git pull --ff-only
	$(MAKE) deploy

deploy-logs:
	$(COMPOSE_PROD) logs -f --tail 100

# Notifications to devices: installs the service account key koined sends
# them with; make deploy turns them on. make push-key FILE=key.json
push-key:
	@sh deploy/scripts/set-push-key.sh '$(FILE)'

# A lost authenticator with no recovery codes left: the next sign-in of
# ADMIN (default: admin) sets up a new second factor.
reset-totp:
	$(COMPOSE_PROD) exec koined koined --reset-totp '$(or $(ADMIN),admin)'

# The secret files belong to koined's user; read it from a throwaway container.
admin-password:
	@docker run --rm --network none -v "$$PWD/deploy/secrets:/s:ro" alpine:3.20 cat /s/admin_password; echo
