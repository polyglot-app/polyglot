import { type SerializedPageTree, useFumadocsLoader } from 'fumadocs-core/source/client';
import type { TOCItemType } from 'fumadocs-core/toc';
import { DocsLayout } from 'fumadocs-ui/layouts/docs';
import {
  DocsDescription,
  DocsPage,
  DocsTitle,
} from 'fumadocs-ui/layouts/docs/page';
import { AbbrText } from '@/components/i18n';
import { Provider, type ProviderProps } from '@/components/provider';
import { baseOptions } from '@/lib/layout.shared';

export interface DocsProps extends ProviderProps {
  tree: SerializedPageTree;
  title: string;
  description?: string;
  toc: TOCItemType[];
}

/**
 * The React island of docs pages, the content is passed as children.
 */
export function Docs({
  tree,
  title,
  description,
  toc,
  children,
  ...props
}: DocsProps) {
  const data = useFumadocsLoader({ tree });

  return (
    <Provider {...props}>
      <DocsLayout {...baseOptions(props.locale)} tree={data.tree}>
        <DocsPage toc={toc}>
          <DocsTitle>
            <AbbrText text={title} locale={props.locale} />
          </DocsTitle>
          {description ? (
            <DocsDescription>
              <AbbrText text={description} locale={props.locale} />
            </DocsDescription>
          ) : null}
          {children}
        </DocsPage>
      </DocsLayout>
    </Provider>
  );
}
