# Bounded context layout assessment

This review covers all 14 boundaries in the context map at `95ee0e3`.
It identifies three responsibilities whose rules and adapters would be
easier to change together. [Context map](context-maps/wot-server.cml) ·
[Reviewed revision](https://github.com/gabrielhamel/wot-server/commit/95ee0e3793ff084b796c8dde4d546cb7ffb6360e) ·
[Directory guideline](../AGENTS.md#directory-organization)

## Refactor backlog

Start with battle chat, then take the other items independently. Keep the
public crate and browser entry points stable. Update imports, the context’s
source guide and affected test filters alongside each move. [Workflow tests](testing.md#focused-workflow-tests)

- [ ] **Battles — start with battle chat.** Changes to channel selection
  and late entrants touched the chat rules and the adapter that delivers
  messages. Group the audience, history and cooldown rules, the typed chat
  request, and the chat-specific Mercury codec under `chat/`. Keep shared
  Mercury dispatch, tactical ping processing and arena state at context
  scope. Have the arena supply the recipient facts and deliver the
  result so its private participant state stays encapsulated. Verify that
  loading seats retain eligible history, entered seats receive live
  messages, and an invalid channel preserves its rejection.
  [Recipient rules](../src/battles/src/domain/chat.rs) ·
  [Native decoder](../src/battles/src/infrastructure/mercury/chat.rs) ·
  [Battle chat flow](../tests/support/battle_chat_flow.rs) ·
  [Channel selection change](https://github.com/gabrielhamel/wot-server/pull/152) ·
  [Late entrant change](https://github.com/gabrielhamel/wot-server/pull/153)

  Defer a spotting move. Its adapter also handles spectator focus and
  publishes minimap and vehicle visibility changes. Revisit when a
  spotting rules and delivery can move together while the arena retains
  spectator and viewpoint orchestration. Ammunition
  and armor already have focused domain modules, while projectile flight
  and damage resolution use several mechanics together.
  [Spotting adapter](../src/battles/src/infrastructure/spotting.rs) ·
  [Ammunition](../src/battles/src/domain/ammunition.rs) · [Armor](../src/battles/src/domain/armor.rs)

- [ ] **Player Administration — group battle setup.** The dashboard uses the
  same loadout decision when editing a seat, restoring a named setup and
  launching it. Group that decision, the battle-specific request types and
  HTTP calls, and the battle handlers and views under `battle_setup/`, in
  their respective layers. Leave dashboard authentication, the shared
  request client and route composition at context scope. Verify that a
  restored loadout with incompatible shells displays, saves and launches
  with the same replacement rounds. Exercise the HTTP launch through Player
  Sessions as well as the browser.
  [Loadout rule](../src/player-administration/src/application/battle-weapon-loadout.ts) ·
  [Battle routes](../src/player-administration/src/presentation/battles.rs) ·
  [Dashboard tests](../src/player-administration/src/presentation/web/admin.web.test.tsx) ·
  [Launch flow](../tests/support/admin_battle_flow.rs)

- [ ] **Accounts — group Store offer fulfillment.** The garage evaluates an
  offer against an account for both listing and purchase. Group that
  eligibility rule, the purchase planner and the adapter that supplies
  item facts under `offer_fulfillment/`. Keep quote validation in Store.
  Keep the account snapshot, shared catalog construction and revision-checked
  commit with the Accounts garage. Verify that insufficient funds and stale
  revisions prevent fulfillment, and that a successful purchase charges once
  and advances the garage by one revision. Keep crew-book training in its
  current files, which already isolate the rule and its catalog reader.
  [Eligibility](../src/accounts/src/domain/store.rs) ·
  [Planner and tests](../src/accounts/src/application/store.rs) ·
  [Catalog adapter](../src/accounts/src/infrastructure/client/store.rs) ·
  [Garage commit](../src/accounts/src/application/garage.rs)

## Contexts to keep as they are

| Context | Decision and reason |
| --- | --- |
| Player Sessions | **Keep layers.** Login admission must observe writes to the same account, and the native and dashboard launch paths share one garage-to-arena handoff. The gateway already groups room and social adapters. Splitting it by caller would scatter session ownership. [Write completion](../src/player-sessions/src/infrastructure/gateway/account_updates.rs) · [Arena handoff](../src/player-sessions/src/infrastructure/gateway/battles.rs) |
| Social | **Keep layers.** Contacts and friendships use the same roster limits. Private messages must check bilateral blocks under the same ordered participant locks as contact updates. The database adapter already groups SQL by operation while allowing one send transaction to protect eligibility, the message and both recent windows. [Contact locks](../src/social/src/infrastructure/contacts.rs) · [Conversation writes](../src/social/src/infrastructure/conversations.rs) |
| Store | **Keep layers.** The in-game and dashboard storefronts use the same quote and checkout workflow. Eligibility and the revision-checked inventory purchase belong to Accounts. A separate tree per storefront would divide the shared workflow at the choice of caller. [Store checkout](../src/store/src/application/mod.rs) · [Accounts purchase rules](../src/accounts/src/domain/store.rs) |
| Training Rooms | **Keep layers.** The registry enforces one room per member. Host actions, readiness and round confirmation operate on the same roster. A repeat join must preserve both the seat and its confirmation. [Registry](../src/training-rooms/src/application/mod.rs) · [Retry and membership tests](../src/training-rooms/src/application/tests.rs) |

## Supporting, offline and external contexts

| Context | Decision and reason |
| --- | --- |
| Game Resources | **Keep the existing modules.** Callers already select catalog, map or script readers through Cargo features. All three use the bundle manifest and resource lookup. [Feature definitions](../src/resources/Cargo.toml) · [Reader entry points](../src/resources/src/lib.rs) |
| Shared Kernel | **Keep the domain-only layout.** Account identifiers, vehicle fittings and collision calculations have named domain modules. Their consumers own persistence and transport. [Domain modules](../src/shared-kernel/src/domain) |
| Platform | **Keep the existing grouping.** Mercury already groups framing, dispatch and script handling. Client formats and telemetry have their own modules with independent consumers. [Mercury](../src/shared-infrastructure/src/mercury) · [Platform source guide](../src/shared-infrastructure/README.md) |
| Bot Controller (QuickyBaby) | **Defer armor estimation.** The domain estimates armor from observed poses and the adapter loads visible vehicle models from local resources. Those files already meet at a small interface. Revisit if changes to the estimates repeatedly require changes to model loading. Keep seat observations and connection handling at connector scope. [Estimator](../bots/bot-quickybaby/src/domain/armor.rs) · [Model loader and resource-backed test](../bots/bot-quickybaby/src/infrastructure/armor.rs) |
| Resource Extraction | **Keep layers.** One extraction run selects inputs, reads client packages and writes one bundle. Scenery conversion already has focused modules behind that pipeline. [Extraction workflow](../tools/wot-extract/src/application/mod.rs) · [Scenery adapters](../tools/wot-extract/src/infrastructure/obstacles) |
| Binary Mapping | **Keep layers.** The CLI invokes one investigation. Its static analysis passes contribute to the same evidence model and report. [Investigation source guide](../tools/wot-binary-map/src/binary_mapping/README.md) |
| Game Client | **External.** The installed client supplies compatibility evidence. This repository owns the adapters that read its data and communicate with it. [Client setup](game-client.md) |

The map also refers to Server Runtime as the composition root and Bot
Protocol as the published Battles wire contract.
[Runtime responsibilities](../src/server-runtime/README.md) · [Bot Protocol](../src/bot-protocol/README.md)
