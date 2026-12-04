import { createRoot } from "react-dom/client";
import { isTauri } from "@tauri-apps/api/core";
import { QuickEntryWindow } from "./QuickEntryWindow";
import "../../styles/quick-entry.css";

const root = document.getElementById("root");
if (root && isTauri()) createRoot(root).render(<QuickEntryWindow />);
