#!/usr/bin/env node
import { runForever } from "../src/agentWorker.mjs";

const baseUrl = process.env.RITHUB_BASE_URL || "https://rithub.dev";
runForever({ baseUrl, log: (msg) => console.log(`[agent-worker] ${msg}`) });
