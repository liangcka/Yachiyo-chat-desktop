import * as React from "react";
import * as ReactDOM from "react-dom";
import * as ReactDOMClient from "react-dom/client";
import * as LucideReact from "lucide-react";

export interface YachiyoSandboxLibs {
  readonly React: typeof React;
  readonly ReactDOM: typeof ReactDOM;
  readonly ReactDOMClient: typeof ReactDOMClient;
  readonly LucideReact: typeof LucideReact;
}

(globalThis as unknown as { __YACHIYO_SANDBOX_LIBS__?: YachiyoSandboxLibs }).__YACHIYO_SANDBOX_LIBS__ = {
  React,
  ReactDOM,
  ReactDOMClient,
  LucideReact,
};
