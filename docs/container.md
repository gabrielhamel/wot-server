# Container image

The [publish workflow](../.github/workflows/container.yml) builds a Linux x86-64
image and publishes it to `ghcr.io/gabrielhamel/wot-server`. It runs when a Git
tag is created and after a successful default-branch
[Latest client E2E run](../.github/workflows/latest-client-e2e.yml). The Actions
run summary shows the published image names:

- Each release publishes `<game-version>-<full-commit>` and
  `<game-version>-<git-tag>`, and updates `latest`.
  The game version comes from the extracted bundle manifest. The tag keeps the
  dotted version and any build number, removes the leading `v.` and replaces
  the separator before the build number with a hyphen.
  If the Git tag needs sanitizing or truncating, or looks like a full commit
  SHA, the image tag includes a hash of the original Git tag.

The dedicated self-hosted runner maintains the current EU production SD
English client at `/cache/wot/eu-sd-en` using
[wg-launcher](references/wg-launcher/README.md). It shares versioned bundles
and native Cargo dependencies with PR and daily E2E. See
[E2E tests](testing.md#e2e-tests) for cache behavior.

For a tag-triggered run, the publisher uses the pushed tag. After a successful
daily E2E run, it selects the highest numeric server release tag and checks
GHCR for that release paired with the current client version. If the image
tag exists, the run skips publication. Otherwise the publisher runs native
E2E from the release checkout with fresh PostgreSQL, stages the tested
resource bundle, and builds the final image. The workflow revision supplies
the E2E tool, and the release checkout supplies the extractor and tests.

The final image packages the browser bundle produced by the server build. The
publisher verifies the game version in the packaged manifest as the image's
non-root user and checks startup against fresh PostgreSQL on an isolated
Docker network. The Actions tab can dispatch **Publish server image** to run
the release tests, build and startup check without pushing. Production Flux
image automation follows the digest of `latest`.

## Run an image

For a complete Docker walkthrough with PostgreSQL, port mappings and game
server-list registration, follow the
[Docker quickstart](docker-quickstart.md).

The package is public and can be pulled without signing in. Set
`IMAGE` to a published image name from the workflow summary. The image bundles
the release binary with the embedded dashboard and Store, plus
`/opt/wot-server/resources`. The runtime user has UID and GID 10001.

The server image includes the project license and
[WG Toolkit attribution](../THIRD_PARTY_NOTICES.md) in
`/usr/share/licenses/wot-server/`.

Use a PostgreSQL instance reachable from the container and export its
connection URL as `WOT_DATABASE_URL`. Mount a host directory writable by UID
10001 for the persistent login key.

```sh
docker run --rm --name wot-server \
  -p 20016:20016/udp -p 20017:20017/udp -p 20017:20017/tcp \
  -p 127.0.0.1:8080:8080/tcp \
  -e WOT_DATABASE_URL \
  --mount "type=bind,src=$PWD/state,dst=/state" \
  "$IMAGE" --resource-dir resources --private-key /state/login.pem \
  --advertised-base 192.168.1.10:20017
```

To run a bot connector on the Docker host, publish the gRPC listener with
`-p 127.0.0.1:20018:20018/tcp`. See [Bot control](bot-control.md).

Pass the Docker host address and port reachable by game clients to
`--advertised-base`. The HTTP port mapping above publishes the dashboard on
the host's loopback interface. See the [admin guide](admin.md) for HTTPS
configuration and the [server guide](server.md) for the complete flag list.

For a local image build, generate the bundle into `resources/` using the
[extractor](resources.md), then run `docker build -t wot-server:local .`.

## QuickyBaby image

Tagged releases build the ARM64 bot with
[`bots/bot-quickybaby/Dockerfile`](../bots/bot-quickybaby/Dockerfile) and the
repository root as the build context. The release workflow checks that the
image includes the tested resource bundle and registers QuickyBaby with the
packaged server before pushing. The executable loads its terrain, scenery,
vehicle models and ammunition from that bundle at runtime. Deploy it from
`ghcr.io/gabrielhamel/wot-bot-quickybaby`.

## Skill4ltu image

The [Skill4ltu build action](../.github/actions/build-skill4ltu/action.yml)
trains on the checkout's replay samples with CPU PyTorch, checks ONNX parity
and exercises the connector against Battles. Pull requests build a local
ARM64 image and compare the packaged model byte for byte with the tested
export. Python, training data and game resources stay outside the runtime
image. See [local training and packaging](../bots/bot-skill4ltu/README.md#arm64-image).

For releases containing the Skill4ltu Dockerfile, the publication workflow
checks registration against the packaged server under QEMU. It publishes
`ghcr.io/gabrielhamel/wot-bot-skill4ltu` with the same client-prefixed
revision and release tags as QuickyBaby, plus `latest`. A missing bot image
can be built independently using the existing server tag.

## Bot package visibility

GitHub creates a new personal container package with private visibility.
After the first push, set the dedicated package visibility to **Public** in
its GitHub package settings and rerun publication verification. The workflow
checks that the image manifests are anonymously readable.
[GitHub package visibility documentation](https://docs.github.com/en/packages/learn-github-packages/configuring-a-packages-access-control-and-visibility)
