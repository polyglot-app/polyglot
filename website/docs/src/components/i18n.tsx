import { Fragment } from 'react';
import { t } from '@/i18n';

export interface TProps {
  id: string;
  params?: Record<string, string | number>;
  locale?: string;
}

/**
 * Renders a localized Polyglot string, converting inline backtick spans
 * (`code`) into `<code>` elements so translators work on complete sentences.
 */
export function T({ id, params, locale }: TProps) {
  const text = t(id, params, locale);
  const parts = text.split(/(`[^`]+`)/g);
  if (parts.length === 1) {
    return <>{text}</>;
  }
  return (
    <>
      {parts.map((part, index) => {
        if (part.startsWith('`') && part.endsWith('`') && part.length >= 2) {
          return <code key={index}>{part.slice(1, -1)}</code>;
        }
        return <Fragment key={index}>{part}</Fragment>;
      })}
    </>
  );
}

/**
 * Renders a localized Polyglot string as a paragraph (`<p>`).
 */
export function P(props: TProps) {
  return (
    <p>
      <T {...props} />
    </p>
  );
}
