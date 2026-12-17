import { Fragment } from 'react';
import { t } from '@/i18n';
import { splitAcronymSegments } from '@/i18n/abbr';

export interface TProps {
  id: string;
  params?: Record<string, string | number>;
  locale?: string;
}

/**
 * Renders plain text with known acronyms wrapped in `<abbr title="...">` elements.
 */
export function AbbrText({ text, locale }: { text: string; locale?: string }) {
  const segments = splitAcronymSegments(text, locale);
  if (segments.length === 1 && !segments[0].abbrTitle) {
    return <>{text}</>;
  }
  return (
    <>
      {segments.map((seg, idx) =>
        seg.abbrTitle ? (
          <abbr key={idx} title={seg.abbrTitle}>
            {seg.text}
          </abbr>
        ) : (
          <Fragment key={idx}>{seg.text}</Fragment>
        ),
      )}
    </>
  );
}

/**
 * Renders a localized Polyglot string, converting inline backtick spans
 * (`code`) into `<code>` elements and wrapping acronyms in `<abbr>` elements
 * so translators work on complete sentences.
 */
export function T({ id, params, locale }: TProps) {
  const text = t(id, params, locale);
  const parts = text.split(/(`[^`]+`)/g);
  return (
    <>
      {parts.map((part, index) => {
        if (part.startsWith('`') && part.endsWith('`') && part.length >= 2) {
          return <code key={index}>{part.slice(1, -1)}</code>;
        }
        return <AbbrText key={index} text={part} locale={locale} />;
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
