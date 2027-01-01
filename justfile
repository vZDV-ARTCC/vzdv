default: build

build:
  cargo b
  cargo +nightly clippy
  cargo t

test-js:
  node --test vzdv-site/js-tests/ids_page.test.js vzdv-site/js-tests/ids_tools.test.js vzdv-site/js-tests/ids_layout.test.js vzdv-site/js-tests/ids_routes.test.js

build-release:
  cargo b --release --features vzdv-site/bundled

# Build the Docker images, on this machine
images:
  docker/deploy.sh images

# Build the images, send them to the droplet and start them; goes back if they don't start
deploy:
  docker/deploy.sh deploy

# Go back to the images from before the last deploy
rollback:
  docker/deploy.sh rollback

# Any docker compose command on the droplet: just compose ps, just compose logs -f site
compose *args:
  docker --host "${VZDV_HOST:-ssh://zdv-droplet-1}" compose {{args}}
