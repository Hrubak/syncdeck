import type { Backend } from "./backend";
import { createMockBackend } from "./mock";
import { createTauriBackend } from "./tauri";

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
const forceMock = typeof localStorage !== "undefined" && localStorage.getItem("syncdeck.forceMock") === "1";

export const api: Backend = inTauri && !forceMock ? createTauriBackend() : createMockBackend();
export type { Backend };
