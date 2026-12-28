# Model-level Fast and Ultra Fast profiles

A model can offer Fast (`fastMode`), Ultra Fast (`ultraFastMode`), either
profile alone, or neither. Configuration also accepts `fast_mode` and
`ultra_fast_mode`. Each request selects at most one profile, independently
of thinking. Use the deployment's actual model ID, parameters or headers for
each tier. The model ID below is an example.

```json
{
  "id": "logical-model",
  "fastMode": {
    "mode": "priority"
  },
  "ultraFastMode": {
    "mode": "model",
    "model": "example-ultra-deployment"
  }
}
```

Both profiles support the same request mappings.

- `priority` sends `service_tier: "priority"`.
- `ultrafast` sends `service_tier: "ultrafast"`, the default Ultra Fast tier for ChatGPT/OpenAI.
- `speed` sends `speed: "fast"`. On Anthropic, it also merges
  `fast-mode-2026-02-01` into `anthropic-beta`, preserving existing flags.
- `model` requires a nonempty upstream model ID. The logical ID stays the same.
- `custom` requires a nonempty `params` object or `headers` map.

All modes accept optional `params` and `headers` overlays. Params shallowly
override the mode defaults and ordinary sampling parameters. Header names are
case-insensitive. Invalid header names/values, non-object params, and incomplete
profiles fail configuration parsing/provider construction with an error.
`model` is only valid in `model` mode.
Model routing must use that mode, not a `params.model` override, so opaque
Responses history stays scoped to the model that actually produced it.

```json
{
  "id": "logical-model",
  "fastMode": {
    "mode": "model",
    "model": "explicit-highspeed-variant",
    "params": { "service_tier": "priority" },
    "headers": { "x-gateway-fast": "enabled" }
  }
}
```

A `modelOverrides` entry replaces each supplied profile in full. An omitted
profile keeps its base configuration. Removing a profile from both the base
and the override removes that capability.

The default factory uses `FastTier::Off`. Choose `FastTier::Fast` or
`FastTier::UltraFast` to request a configured profile.

```rust,ignore
ProviderFactory::build_with_fast_mode(&config, observer, conversation, FastTier::UltraFast)?;
```

Direct callers can use `RigProvider::new(...)?.with_fast_mode(FastTier::Fast)`.
Off and missing profiles use the model's ordinary request settings.
The resolved wire model is also the Responses replay identity, so switching
between ordinary and mapped Fast models cannot replay the other model's opaque
items. Effective route headers also participate in that identity, preventing
replay across gateway accounts selected by a Fast profile.
Responses overlays are applied after the SDK's typed conversion, for HTTP
and WebSockets alike. All four profile keys stay local.

Anthropic protocol reference:
<https://platform.claude.com/docs/en/build-with-claude/fast-mode>
(verified during implementation). Fast availability, account permissions,
pricing, and support for any supplied wire id remain deployment-specific.
