/** Interface text in Simplified Chinese and English; the system language decides. */

import type { Problem } from "./api";

const zh = {
  search: "搜索名称、账号、备注或标签",
  pinned: "置顶",
  all: "全部",
  results: "搜索结果",
  copied: "已复制",
  copiedToast: (s: number) => (s > 0 ? `已复制 · ${s} 秒后从剪贴板清除` : "已复制"),
  next: "下一个",
  generate: "生成",
  noMatch: "没有匹配的条目",
  emptyTitle: "还没有账号",
  add: "添加账号",
  manage: "在浏览器中管理",
  settings: "设置",
  needsPassword: "输入主口令以打开数据",
  password: "主口令",
  unlock: "打开",
  wrongPassword: "主口令不正确",
  enterPassword: "请输入主口令",
  language: "语言",
  followSystem: "跟随系统",
  unavailable: "暂时无法打开数据",
  handleInMain: "在主窗口中处理",
  retry: "重试",
  copyFailed: "复制失败",
  seconds: (s: number) => `${s} 秒`,
  noCode: "无法计算",
  problems: {
    DATA_MISSING: "数据文件不见了。如果移动过它，请放回原处后点“重试”",
    KEY_MISSING: "本机找不到这份数据的密钥",
    DAMAGED: "数据文件已损坏",
    NEWER_FORMAT: "数据由更新版本的 OTPKeep 写入，请先更新",
    KEYSTORE_UNAVAILABLE: "系统钥匙串暂时不可用",
    BUSY: "另一个 OTPKeep 正在使用这些数据",
    IO: "无法读取数据目录",
    NO_DATA_DIR: "找不到数据目录",
  } satisfies Record<Problem, string>,
};

export type Strings = typeof zh;

const en: Strings = {
  search: "Search names, accounts, notes or tags",
  pinned: "Pinned",
  all: "All",
  results: "Results",
  copied: "Copied",
  copiedToast: (s: number) => (s > 0 ? `Copied · clipboard clears in ${s}s` : "Copied"),
  next: "Next",
  generate: "Generate",
  noMatch: "Nothing matches",
  emptyTitle: "No accounts yet",
  add: "Add account",
  manage: "Manage in the browser",
  settings: "Settings",
  needsPassword: "Enter the master password to open your data",
  password: "Master password",
  unlock: "Open",
  wrongPassword: "The master password is not correct",
  enterPassword: "Enter the master password",
  language: "Language",
  followSystem: "System",
  unavailable: "The data cannot be opened right now",
  handleInMain: "Handle it in the main window",
  retry: "Try again",
  copyFailed: "Could not copy",
  seconds: (s: number) => `${s}s`,
  noCode: "Unavailable",
  problems: {
    DATA_MISSING: "The data file is missing. If you moved it, put it back and choose Try again",
    KEY_MISSING: "This device does not have the key for this data",
    DAMAGED: "The data file is damaged",
    NEWER_FORMAT: "A newer OTPKeep wrote this data; please update first",
    KEYSTORE_UNAVAILABLE: "The system keychain is unavailable right now",
    BUSY: "Another OTPKeep is using this data",
    IO: "The data directory cannot be read",
    NO_DATA_DIR: "The data directory cannot be found",
  },
};

export function strings(language: string): Strings {
  return language.toLowerCase().startsWith("zh") ? zh : en;
}
