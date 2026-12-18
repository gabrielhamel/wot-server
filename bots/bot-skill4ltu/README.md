# Skill4ltu

Skill4ltu is an experimental driving connector. A recurrent network predicts
throttle and steering from the driver's own recent hull poses. It has no route
planner, terrain awareness, targeting or firing. It can stop, run into cover
or keep driving straight. Register it on a test server where that behavior
is appropriate. Random battles can also assign seats to registered connectors.

## Architecture

Skill4ltu runs as a standalone Rust process. Battles owns simulation,
visibility and command validation. The connector owns the model and the
decision for each assigned tank. Both replay sampling and live play use
the same [history builder](src/domain.rs) so that frame order, units and
missing observations have the same meaning.

```text
Local experiment
Replay → Rust sampler → Parquet → PyTorch GRU → candidate ONNX + test vectors
                                                     │
                                    evaluate and commit the selected ONNX
                                                     │
Live battle                                          ▼
Battles → gRPC → seat history → CPU inference → throttle and steering
   ▲                                                     │
   └──────────────────── gRPC drive command ─────────────┘
```

At startup the [model adapter](src/infrastructure/model.rs) checks the
tensor shapes and runs a prediction before registration. Each decision
uses the last ten frames. The GRU processes that window from scratch,
so seats share the loaded weights but never share motion history. The
three-second displacement prediction helps train the shared network.
It does not select a destination or issue a waypoint command.

## Roadmap

The long-term goal is to learn useful decisions from human play while
respecting the [player observation boundary](../../docs/bot-control.md).
Only the first step is implemented. The following steps are proposals.

1. **Imitate driving.** Learn motion continuation from the driver's own
   poses. Verify that a tank can leave spawn under the live controller.
2. **Learn when to change course.** Reserve unseen battles before tuning.
   Measure starts, stops, reversals and turns separately. Compare against
   continuing the previous action and measure how often the bot gets
   stuck in closed-loop tests. Straight driving dominates the current data.
3. **Navigate using local context.** Resolve terrain and obstacles from
   public map resources in the connector. Reconstruct the same features
   during training. Measure collisions and progress toward a destination
   on maps excluded from training.
4. **Add tactical decisions.** First establish which sightings, aim changes
   and shots can be reconstructed at the correct time for the recorder.
   Evaluate target selection, aiming and firing separately before combining
   them with driving. Never feed hidden vehicles or future events into a
   live decision.

## Run

```sh
cargo run --locked -p bot-skill4ltu -- --model bots/bot-skill4ltu/model/skill4ltu.onnx
```

Use `--endpoint` to override `http://127.0.0.1:20018`. In **Admin → Battles**,
add a bot and choose **Skill4ltu** under **Behavior**. The live registration
supplies the connector ID. No server configuration or Python process is needed
for inference. See [bot control](../../docs/bot-control.md) for network access.

## ARM64 image

Build from the repository root. Docker copies the [committed ONNX model](model/skill4ltu.onnx)
directly into the runtime image. A fresh checkout needs no replay files,
Python environment or training step to build the image.

Use a server endpoint reachable from the container.
Passing arguments to Docker replaces the default model argument, so supply
both options when changing the endpoint.

```sh
docker build --platform linux/arm64 -f bots/bot-skill4ltu/Dockerfile -t skill4ltu:local .
docker run --rm --read-only --cap-drop=ALL --platform linux/arm64 skill4ltu:local \
  --endpoint=http://host.docker.internal:20018 --model=/opt/bot-skill4ltu/skill4ltu.onnx
```

See [image publication](../../docs/container.md#skill4ltu-image) for CI checks and release tags.

## Observation and action contract

- The [sampler](examples/dataset.rs) uses the offline replay library to match
  the recorder, select the active period and stop before death or round end.
  It skips training rooms and zero-time starts. Every 200 ms it takes the
  latest world pose no older than 250 ms. Only past and present poses enter
  the history.
- The [domain](src/domain.rs) builds a ten-frame, oldest-first window with
  zero padding. Each frame has longitudinal and rightward speed divided by
  20 m/s, sine of the yaw change divided by elapsed seconds, pitch and roll
  in radians, sine and cosine of yaw, a valid-frame indicator and an opening
  feature declining linearly from one to zero over ten seconds since the first
  active sample. A gap over 350 ms clears motion history.
- The [application](src/application.rs) tracks each active living seat.
  [gRPC](src/infrastructure/session.rs) keys seats by arena and bot, starts
  fresh on assignment and removes them on closure. Only the native driver's
  own pose in BattleStarted and Poses feeds the network. A late attachment
  starts a new opening window. The connector sends at most one outstanding
  request per seat, with a two-second timeout.
- The [network](training/train.py) encodes each frame into 24 features and
  uses a 24-unit GRU. The [CPU adapter](src/infrastructure/model.rs) consumes
  float32 tensors of shape [1,10,9]. Its [1,8] output contains three throttle
  logits (neutral, forward, reverse), three steering logits (straight, left,
  right) and predicted three-second displacement in hull coordinates divided
  by 30 metres. The displacement head learns a correction to constant velocity.
  Only the two highest-scoring control classes drive the tank at full speed.
  Braking and speed limits have no dedicated labels in this corpus.
- Control targets use the last observed engineMode direction bits at
  t + 200 ms. They approximate held controls. Displacement uses the latest
  pose at t + 3 seconds. Neither target, the results nor other entities
  enter the network. The model learns motion continuation, with no evidence
  yet that it can navigate a map.

## Verify

```sh
cargo test --locked -p bot-skill4ltu -p wot-replay --all-targets
export SKILL4LTU_MODEL="$PWD/bots/bot-skill4ltu/model/skill4ltu.onnx"
cargo build --locked -p bot-skill4ltu
export SKILL4LTU_BIN="$PWD/target/debug/bot-skill4ltu"
export WOT_RESOURCE_DIR="$PWD/resources"
cargo test --locked -p wot-battles skill4ltu_tests -- --ignored --nocapture
```

The opt-in Battles test needs an extracted resource bundle. It registers
the executable over loopback, reserves a seat through the registry used by
Admin and measures six simulated seconds on flat terrain. It checks departure
from rest. It does not evaluate obstacle avoidance or combat quality.

## Train a candidate locally

Run these commands from the workspace root with Python 3.11 and Cargo. The
example reads the [sample replays](../../docs/replay-samples/).
Use one recording per battle. File hashes remove byte-identical duplicates,
but cannot identify different recordings of the same match.

```sh
python3.11 -m venv .local/skill-env
. .local/skill-env/bin/activate
python -m pip install -r bots/bot-skill4ltu/training/requirements.txt
cargo build --locked -p bot-skill4ltu --example dataset
python bots/bot-skill4ltu/training/dataset.py target/debug/examples/dataset docs/replay-samples .local/drive.parquet
python bots/bot-skill4ltu/training/train.py .local/drive.parquet .local/skill4ltu.onnx
```

The dataset, candidate model and sibling JSON parity vectors stay under the ignored
`.local/` directory. Only the trusted ONNX file is needed to run the bot.
Training loads this small dataset into memory. The model uses a fixed seed,
one CPU thread and twelve epochs. Every fifth sorted replay digest goes to
validation before sampling training batches. Opening examples from the first
five seconds get 24 extra copies during training because stationary intervals
otherwise dominate the decision at rest.

## Promote a model

1. Compare the candidate with the committed model on the same held-out
   battles. Report control changes separately from overall accuracy and
   check the three-second position error.
2. Check the Rust predictions against the PyTorch vectors. Run the battle
   test in [Verify](#verify) with the candidate path to check live driving.

   ```sh
   export SKILL4LTU_MODEL="$PWD/.local/skill4ltu.onnx"
   cargo test --locked -p bot-skill4ltu --test model -- --ignored
   cargo test --locked -p wot-battles skill4ltu_tests -- --ignored --nocapture
   ```

3. If accepted, copy the candidate to `bots/bot-skill4ltu/model/skill4ltu.onnx`.
   Commit that file with its evaluation results and any changes to the
   observation or action contract. Keep Parquet and JSON files local.
   CI tests the committed model and checks that Docker packages identical
   bytes. To roll back, restore the previous model and its matching contract.

## Glossary

A **seat** is one assigned tank in one arena. A **window** is the pose history
for one decision. A **logit** is the model score for one action class.
