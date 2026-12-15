import type { BotSummary } from "../src/generated/types.js";

declare const summary: BotSummary;
summary.botId;
// Rust's camelCase wire rename is authoritative; snake_case must not compile.
// @ts-expect-error generated public contracts reject Rust field spelling
summary.bot_id;
