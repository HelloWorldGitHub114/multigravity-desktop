import { useI18n, type MessageKey } from "./i18n";

type Hint = Extract<MessageKey, `native.${string}`>;

const errorHints = {
  disk_full: "native.diskFull",
  permission_denied: "native.permission",
  invalid_preferences: "native.invalidPreferences",
  invalid_proxy: "native.proxy",
  invalid_port: "native.port",
  integrity: "native.integrity",
  file_io: "native.open",
} as const satisfies Record<string, Hint>;

interface NativeMessageProps {
  hint: Hint;
  detail: string;
  message?: string;
}

// 原生错误和外部 CLI 输出保留原文，界面按当前操作给出本地化处理提示。
export function NativeMessage({ hint, detail, message }: NativeMessageProps) {
  const { locale, t } = useI18n();
  const tag = /\[desktop:([a-z_]+)\] /.exec(detail);
  const code = tag?.[1];
  const known = code && Object.hasOwn(errorHints, code)
    ? errorHints[code as keyof typeof errorHints]
    : undefined;
  if (!known && locale === "zh-CN" && detail) return <bdi>{detail}</bdi>;
  const summary = known ? t(known) : message ?? t(hint);
  const diagnostic = known && tag ? detail.replace(tag[0], "") : detail;
  return (
    <>
      {summary}
      {diagnostic && diagnostic !== summary && (
        <details className="native-details">
          <summary>{t("native.details")}</summary>
          <bdi>{diagnostic}</bdi>
        </details>
      )}
    </>
  );
}
