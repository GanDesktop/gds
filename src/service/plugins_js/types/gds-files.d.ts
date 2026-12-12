// Type definitions for GDS Files JavaScript Plugins (apiVersion: 1)
// Place this file in ~/.config/gds/app/files/plugins/gds-files.d.ts
// or add `// @ts-check` + `/// <reference path="./gds-files.d.ts" />` to your plugin.

export type LocalizedText =
  | string
  | {
      default?: string;
      [locale: string]: string | undefined;
    };

export type IconSpec =
  | string
  | { builtin: string }
  | { theme: string; fallback?: string }
  | { path: string; fallback?: string };

export type Placement = "actions" | "top_level";

export type DynamicProp<T> = T | ((ctx: ActionContext) => T);

export type WhenCondition = WhenFn | WhenPredicate;

export type WhenFn = (
  ctx: ActionContext,
  probe: ProbeApi,
) => boolean | Promise<boolean>;

export interface WhenPredicate {
  surface?: "selection" | "background" | "both";
  selection?:
    | "single"
    | "multiple"
    | "any"
    | "none"
    | number
    | { min?: number; max?: number }
    | { exact: number[] };
  schemes?: string[];
  kinds?: Array<"file" | "directory" | "symlink" | "any">;
  mimeTypes?: string[];
  extensions?: string[];
  basenames?: string[];
  caseSensitive?: boolean;
  folders?: string[];
  capabilities?: string[];
  tryExec?: string[];
}

export interface Plugin {
  apiVersion: 1;
  id?: string;
  name?: LocalizedText;
  menus?: MenuDecl[];
  actions?: ActionDecl[];
  providers?: MenuProviderDecl[];
}

export interface MenuDecl {
  id: string;
  label: LocalizedText;
  icon?: IconSpec;
  parent?: string;
  placement?: Placement;
  order?: number;
}

export interface ActionDecl {
  id: string;
  label: DynamicProp<LocalizedText>;
  tooltip?: DynamicProp<LocalizedText | null>;
  icon?: DynamicProp<IconSpec | null>;
  submenu?: string;
  placement?: Placement;
  order?: number;
  disabled?: DynamicProp<boolean>;
  destructive?: boolean;
  when?: WhenCondition;
  resolve?(
    ctx: ActionContext,
    probe: ProbeApi,
  ):
    | boolean
    | null
    | undefined
    | ResolvedActionPatch
    | Promise<boolean | null | undefined | ResolvedActionPatch>;
  run(ctx: ActionContext, api: ActionApi): void | Promise<void>;
}

export interface ResolvedActionPatch {
  label?: LocalizedText;
  tooltip?: LocalizedText | null;
  icon?: IconSpec | null;
  disabled?: boolean;
  destructive?: boolean;
}

export interface MenuProviderDecl {
  id: string;
  submenu?: string;
  placement?: Placement;
  order?: number;
  when?: WhenCondition;
  resolve(
    ctx: ActionContext,
    probe: ProbeApi,
  ):
    | DynamicMenuNode[]
    | null
    | undefined
    | Promise<DynamicMenuNode[] | null | undefined>;
}

export type DynamicMenuNode =
  | {
      type?: "item";
      id: string;
      label: LocalizedText;
      tooltip?: LocalizedText;
      icon?: IconSpec;
      disabled?: boolean;
      destructive?: boolean;
      order?: number;
      run(ctx: ActionContext, api: ActionApi): void | Promise<void>;
    }
  | {
      type: "submenu";
      id: string;
      label: LocalizedText;
      icon?: IconSpec;
      order?: number;
      items: DynamicMenuNode[];
    }
  | {
      type: "separator";
    };

export interface ActionContext {
  readonly surface: "selection" | "background";
  readonly currentDir: string | null;
  readonly currentDirUri: string | null;
  readonly currentDirScheme: string;
  readonly homeDir: string | null;
  readonly locale: string;
  readonly items: readonly TargetItem[];
}

export interface TargetItem {
  readonly path: string | null;
  readonly uri: string;
  readonly scheme: string;
  readonly name: string;
  readonly stem: string;
  readonly ext: string;
  readonly parentDir: string | null;
  readonly kind: "file" | "directory" | "symlink" | "other";
  readonly mime: string;
  readonly size: number | null;
  readonly modifiedMs: number | null;
  readonly capabilities: {
    readonly readable: boolean;
    readonly writable: boolean;
    readonly executable: boolean;
    readonly owner: boolean;
    readonly local: boolean;
  };
}

export interface ProbeApi {
  readonly fs: ReadOnlyFsApi;
  readonly mime: MimeApi;
  readonly env: EnvApi;
  readonly path: PathApi;
  readonly i18n: I18nApi;
}

export interface ActionApi extends ProbeApi {
  readonly ui: UiApi;
  readonly task: TaskApi;
  readonly files: FilesApi;
  readonly fs: FsApi;
  readonly clipboard: ClipboardApi;
  readonly log: LogApi;
}

export interface MimeApi {
  isSubclass(mime: string, supertype: string): boolean;
}

export interface EnvApi {
  which(program: string): Promise<string | null>;
  get(name: string): string | null;
}

export interface PathApi {
  join(...parts: string[]): string;
  dirname(path: string): string;
  basename(path: string): string;
  extname(path: string): string;
  stem(path: string): string;
  relative(from: string, to: string): string;
  isAbsolute(path: string): boolean;
}

export interface I18nApi {
  resolve(text: LocalizedText): string;
}

export interface FileStat {
  readonly kind: "file" | "directory" | "symlink" | "other";
  readonly size: number;
  readonly modifiedMs: number | null;
  readonly readonly: boolean;
}

export interface DirEntry {
  readonly name: string;
  readonly path: string;
  readonly kind: "file" | "directory" | "symlink" | "other";
}

export interface ReadOnlyFsApi {
  exists(path: string): Promise<boolean>;
  stat(path: string): Promise<FileStat | null>;
  readText(path: string, opts?: { maxBytes?: number }): Promise<string | null>;
  readDir(path: string, opts?: { limit?: number }): Promise<DirEntry[]>;
  findUp(
    startDir: string,
    names: string | string[],
    opts?: { maxDepth?: number },
  ): Promise<string | null>;
}

export interface FsApi extends ReadOnlyFsApi {
  readBytes(path: string, opts?: { maxBytes?: number }): Promise<Uint8Array | null>;
  writeText(path: string, text: string, opts?: { overwrite?: boolean }): Promise<void>;
  writeBytes(path: string, bytes: Uint8Array, opts?: { overwrite?: boolean }): Promise<void>;
  mkdir(path: string, opts?: { recursive?: boolean }): Promise<void>;
}

export interface UiApi {
  notify(
    message: LocalizedText,
    opts?: {
      level?: "info" | "success" | "warning" | "error";
      desktop?: boolean;
    },
  ): void;
  confirm(opts: {
    title: LocalizedText;
    message: LocalizedText;
    confirmLabel?: LocalizedText;
    cancelLabel?: LocalizedText;
    destructive?: boolean;
  }): Promise<boolean>;
  prompt(opts: {
    title: LocalizedText;
    message?: LocalizedText;
    placeholder?: LocalizedText;
    defaultValue?: string;
    password?: boolean;
    confirmLabel?: LocalizedText;
  }): Promise<string | null>;
  terminal(
    argv: string[],
    opts?: {
      title?: LocalizedText;
      cwd?: string;
      env?: Record<string, string>;
      closeOnExit?: "never" | "on_success" | "always";
    },
  ): Promise<void>;
}

export interface ExecResult {
  readonly ok: boolean;
  readonly code: number | null;
  readonly signal: string | null;
  readonly stdout: string;
  readonly stderr: string;
}

export interface TaskApi {
  readonly aborted: boolean;
  onAbort(callback: () => void): void;
  setLabel(label: LocalizedText): void;
  setDetail(detail: string | null): void;
  setProgress(current: number, total: number, detail?: string): void;
  exec(
    argv: string[],
    opts?: {
      cwd?: string;
      env?: Record<string, string>;
      timeoutMs?: number;
      streamDetail?: boolean;
    },
  ): Promise<ExecResult>;
  spawnDetached(
    argv: string[],
    opts?: {
      cwd?: string;
      env?: Record<string, string>;
      externalTerminal?: boolean;
    },
  ): Promise<void>;
}

export interface FilesApi {
  refresh(): Promise<void>;
  navigate(location: string): Promise<void>;
  openTab(location: string, opts?: { activate?: boolean }): Promise<void>;
  select(paths: string[], opts?: { revealHidden?: boolean }): Promise<void>;
  open(path: string, opts?: { chooseApp?: boolean }): Promise<void>;
  openUri(uri: string): Promise<void>;
  trash(paths: string[]): Promise<void>;
  readonly tags: {
    get(path: string): Promise<string[]>;
    set(path: string, tags: string[]): Promise<void>;
    add(path: string, tags: string[]): Promise<void>;
    remove(path: string, tags: string[]): Promise<void>;
  };
}

export interface ClipboardApi {
  readText(): Promise<string | null>;
  writeText(text: string): Promise<void>;
  writeFiles(paths: string[], mode?: "copy" | "cut"): Promise<void>;
}

export interface LogApi {
  debug(...args: unknown[]): void;
  info(...args: unknown[]): void;
  warn(...args: unknown[]): void;
  error(...args: unknown[]): void;
}
