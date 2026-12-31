import { Channel, invoke } from "@tauri-apps/api/core";

export interface TerminalInfo {
  id: number;
  name: string;
  shell: string;
  workspace: string | null;
}

export interface Shell {
  id: string;
  name: string;
}

export const terminalClient = {
  list: () => invoke<TerminalInfo[]>("terminal_list"),
  shells: () => invoke<Shell[]>("terminal_shells"),
  open: (workspace: string | null, shell?: string) => invoke<TerminalInfo>("terminal_open", { workspace, shell }),
  write: (id: number, data: string) => invoke<void>("terminal_write", { id, data }),
  resize: (id: number, cols: number, rows: number) => invoke<void>("terminal_resize", { id, cols, rows }),
  close: (id: number) => invoke<void>("terminal_close", { id }),
  attach(id: number, receive: (packet: Uint8Array | number, ack: () => void, replay?: boolean) => void, error: (reason: unknown) => void) {
    const out = new Channel<ArrayBuffer | number | "replay">();
    let replay = false;
    let alive = true;
    out.onmessage = (packet) => {
      if (!alive) return;
      if (packet === "replay") {
        replay = true;
      } else if (typeof packet === "number") {
        receive(packet, () => {});
      } else if (packet instanceof ArrayBuffer) {
        const count = packet.byteLength;
        receive(new Uint8Array(packet), () => {
          if (alive) void invoke("terminal_ack", { id, generation: out.id, count }).catch(error);
        }, replay);
        replay = false;
      }
    };
    void invoke("terminal_attach", { id, generation: out.id, out }).catch(error);
    return () => { alive = false; };
  },
};
