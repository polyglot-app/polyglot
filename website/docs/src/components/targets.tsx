import { T } from '@/components/i18n';
import { TARGET_SPECS, type SupportLevel } from '@/data/targets';
import { t } from '@/i18n';

function SupportCell({ level }: { level: SupportLevel }) {
  const label = t(`docs.targets.matrix.support.${level}`);
  const cls =
    level === 'yes'
      ? 'text-emerald-700 dark:text-emerald-400 font-medium'
      : level === 'partial'
        ? 'text-amber-700 dark:text-amber-400 font-medium'
        : 'text-fd-muted-foreground';
  return <td className={cls}>{label}</td>;
}

export function TargetsMatrix() {
  return (
    <div className="overflow-x-auto">
      <table>
        <thead>
          <tr>
            <th>{t('docs.targets.matrix.col.format')}</th>
            <th>{t('docs.targets.matrix.col.variables')}</th>
            <th>{t('docs.targets.matrix.col.plurals')}</th>
            <th>{t('docs.targets.matrix.col.select')}</th>
            <th>{t('docs.targets.matrix.col.numbers')}</th>
            <th>{t('docs.targets.matrix.col.dates')}</th>
            <th>{t('docs.targets.matrix.col.markup')}</th>
            <th>{t('docs.targets.matrix.col.comments')}</th>
          </tr>
        </thead>
        <tbody>
          {TARGET_SPECS.map((target) => (
            <tr key={target.id}>
              <td>
                <a href={`#${target.id}`}>
                  <code>{target.id}</code>
                </a>
              </td>
              <SupportCell level={target.variables} />
              <SupportCell level={target.plurals} />
              <SupportCell level={target.select} />
              <SupportCell level={target.numbers} />
              <SupportCell level={target.dates} />
              <SupportCell level={target.markup} />
              <SupportCell level={target.comments} />
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function TargetsList() {
  const specLabel = t('docs.targets.formats.spec_link');

  return (
    <div className="space-y-6">
      {TARGET_SPECS.map((target) => (
        <section key={target.id} id={target.id} className="scroll-mt-24 border-b pb-5 last:border-b-0">
          <h3 className="flex flex-wrap items-baseline gap-2 mt-0 mb-2">
            <span>
              <T id={`docs.targets.format.${target.id}.name`} />
            </span>
            <code className="text-xs font-normal">{target.id}</code>
          </h3>
          <p className="mt-0 mb-2">
            <T id={`docs.targets.format.${target.id}.desc`} />
          </p>
          <p className="my-0 text-sm">
            <a href={target.specUrl} target="_blank" rel="noopener noreferrer">
              {specLabel}
            </a>
          </p>
        </section>
      ))}
    </div>
  );
}
