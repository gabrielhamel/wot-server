# Bounded context layout assessment

The review of all 14 mapped boundaries at `95ee0e3` identified three
responsibilities to group within their existing crates. The remaining
contexts and the reasons for keeping their layouts appear below.
[Context map](context-maps/wot-server.cml) ·
[Reviewed revision](https://github.com/gabrielhamel/wot-server/commit/95ee0e3793ff084b796c8dde4d546cb7ffb6360e) ·
[Directory guideline](../AGENTS.md#directory-organization)

## Implemented refactors

- **Battles — battle chat.** Changes to channel selection and late entrants
  repeatedly touched chat rules and the Mercury adapter together. `chat/`
  groups recipient, history and cooldown rules with the typed chat request
  and native codec. The arena supplies participant state, dispatches tactical
  pings and delivers messages. Its regression tests distinguish loading seats
  that retain eligible history from entered seats that also receive a live
  message. They also cover invalid channel rejections.
  [Recipient rules](../src/battles/src/chat/domain.rs) ·
  [Native decoder](../src/battles/src/chat/infrastructure/decode.rs) ·
  [Battle chat flow](../tests/support/battle_chat_flow.rs)

  Spotting stays in the existing layers. Its adapter manages spectator focus
  as well as minimap and vehicle visibility. Revisit the split when spotting
  rules and delivery can move together while the arena retains viewpoint
  coordination. Ammunition and armor already have focused domain modules,
  and projectile flight and damage resolution use several mechanics together.
  [Spotting adapter](../src/battles/src/infrastructure/spotting.rs) ·
  [Ammunition](../src/battles/src/domain/ammunition.rs) · [Armor](../src/battles/src/domain/armor.rs)

- **Player Administration — battle setup.** The dashboard uses the same
  loadout decision to edit a seat, restore a named setup and launch it.
  `battle_setup/` groups that rule with the browser requests, HTTP handlers
  and views for this workflow. Its [library](../src/player-administration/src/battle_setup/application/mod.rs)
  records each launch after handoff and stores named drafts in the same context.
  Authentication and the shared request client
  serve the whole dashboard. Browser tests exercise restoring incompatible
  shells and verify the replacement rounds shown, saved and submitted.
  [Loadout rule](../src/player-administration/src/battle_setup/application/battle-weapon-loadout.ts) ·
  [HTTP handlers](../src/player-administration/src/battle_setup/presentation/mod.rs) ·
  [Battle setup tests](../src/player-administration/src/presentation/web/battle-setup.web.test.tsx) ·
  [Launch flow](../tests/support/admin_battle_flow.rs)

- **Accounts — Store offer fulfillment.** The garage evaluates an offer
  against an account for both listing and purchase. `offer_fulfillment/`
  groups the eligibility rule, purchase planner and adapter supplying item
  facts. Store owns quote validation. Accounts retains its shared catalog
  construction and garage transaction. Planner tests cover stale revisions,
  insufficient funds, and a purchase that charges once and advances the
  revision once. Crew-book training already isolates its rule and reader.
  [Eligibility](../src/accounts/src/offer_fulfillment/domain.rs) ·
  [Planner and tests](../src/accounts/src/offer_fulfillment/application.rs) ·
  [Catalog adapter](../src/accounts/src/offer_fulfillment/infrastructure.rs) ·
  [Garage commit](../src/accounts/src/application/garage.rs)

## Contexts to keep as they are

| Context | Decision and reason |
| --- | --- |
| Player Sessions | **Keep layers.** Login admission must observe writes to the same account, and the native and dashboard launch paths share one garage-to-arena handoff. The gateway already groups room and social adapters. Splitting it by caller would scatter session ownership. [Write completion](../src/player-sessions/src/infrastructure/gateway/account_updates.rs) · [Arena handoff](../src/player-sessions/src/infrastructure/gateway/battles.rs) |
| Social | **Keep layers.** Contacts and friendships use the same roster limits. Private messages must check bilateral blocks under the same ordered participant locks as contact updates. The database adapter already groups SQL by operation while allowing one send transaction to protect eligibility, the message and both recent windows. [Contact locks](../src/social/src/infrastructure/contacts.rs) · [Conversation writes](../src/social/src/infrastructure/conversations.rs) |
| Store | **Keep layers.** The in-game and dashboard storefronts use the same quote and checkout workflow. Eligibility and the revision-checked inventory purchase belong to Accounts. A separate tree per storefront would divide the shared workflow at the choice of caller. [Store checkout](../src/store/src/application/mod.rs) · [Accounts purchase rules](../src/accounts/src/offer_fulfillment/domain.rs) |
| Training Rooms | **Keep layers.** The registry enforces one room per member. Host actions, readiness and round confirmation operate on the same roster. A repeat join must preserve both the seat and its confirmation. [Registry](../src/training-rooms/src/application/mod.rs) · [Retry and membership tests](../src/training-rooms/src/application/tests.rs) |

## Supporting, offline and external contexts

| Context | Decision and reason |
| --- | --- |
| Game Resources | **Keep the existing modules.** Callers already select catalog, map or script readers through Cargo features. All three use the bundle manifest and resource lookup. [Feature definitions](../src/resources/Cargo.toml) · [Reader entry points](../src/resources/src/lib.rs) |
| Shared Kernel | **Keep the domain-only layout.** Account identifiers, vehicle fittings and collision calculations have named domain modules. Their consumers own persistence and transport. [Domain modules](../src/shared-kernel/src/domain) |
| Platform | **Keep the existing grouping.** Mercury already groups framing, dispatch and script handling. Client formats and telemetry have their own modules with independent consumers. [Mercury](../src/shared-infrastructure/mercury/src/mercury) · [Platform source guide](../src/shared-infrastructure/README.md) |
| Bot Controller (QuickyBaby) | **Defer armor estimation.** The domain estimates armor from observed poses and the adapter loads visible vehicle models from local resources. Those files already meet at a small interface. Revisit if changes to the estimates repeatedly require changes to model loading. Keep seat observations and connection handling at connector scope. [Estimator](../bots/bot-quickybaby/src/domain/armor.rs) · [Model loader and resource-backed test](../bots/bot-quickybaby/src/infrastructure/armor.rs) |
| Resource Extraction | **Keep layers.** One extraction run selects inputs, reads client packages and writes one bundle. Scenery conversion already has focused modules behind that pipeline. [Extraction workflow](../tools/wot-extract/src/application/mod.rs) · [Scenery adapters](../tools/wot-extract/src/infrastructure/obstacles) |
| Binary Mapping | **Keep layers.** The CLI invokes one investigation. Its static analysis passes contribute to the same evidence model and report. [Investigation source guide](../tools/wot-binary-map/src/binary_mapping/README.md) |
| Game Client | **External.** The installed client supplies compatibility evidence. This repository owns the adapters that read its data and communicate with it. [Client setup](game-client.md) |

The map also refers to Server Runtime as the composition root and Bot
Protocol as the published Battles wire contract.
[Runtime responsibilities](../src/server-runtime/README.md) · [Bot Protocol](../src/bot-protocol/README.md)
