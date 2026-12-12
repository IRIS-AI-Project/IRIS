import { useLayoutEffect, useRef, useState } from "react";
import { MaterialButton } from "../components/MaterialButton";
import { AppDialog } from "../components/AppDialog";
import { NavigationDisclosure } from "../components/NavigationDisclosure";
import { useScrollEdgeFade } from "../components/useScrollEdgeFade";
import {
  IconMailChatBubbleTextSquare, IconTravelMapEarth1, IconComputerDatabase,
  IconComputerScreenCurve, IconInterfaceKey, IconInterfaceActivity,
  IconInterfaceChevronDown, IconInterfaceBookOpen,
} from "../CustomIcons";
import { openChangelog } from "../changelog/notice";
import {
  SETTINGS_GROUPS, SETTINGS_SECTIONS, searchSettings,
  type SettingsSection, type SettingsPageId, type SettingsSearchEntry,
} from "./registry";

const icons: Record<string, typeof IconInterfaceKey> = {
  conversation: IconMailChatBubbleTextSquare, internet: IconTravelMapEarth1,
  data: IconComputerDatabase, application: IconComputerScreenCurve,
  connections: IconInterfaceKey, diagnostics: IconInterfaceActivity,
};

export function SettingsNavigation({ current, developerMode = false, onChange }: {
  current: SettingsPageId; developerMode?: boolean;
  onChange: (section: SettingsSection, focusId?: string) => void;
}) {
  const scrollRef = useRef<HTMLElement | null>(null);
  useScrollEdgeFade(scrollRef);
  const [query, setQuery] = useState("");
  const [pickerOpen, setPickerOpen] = useState(false);
  const [collapsedResults, setCollapsedResults] = useState<string[]>([]);
  const activeGroup = SETTINGS_GROUPS.find(group => group.sections.includes(current))?.id;
  const [expandedGroup, setExpandedGroup] = useState<string | null>(activeGroup ?? null);
  useLayoutEffect(() => { setExpandedGroup(activeGroup ?? null); }, [current, activeGroup]);
  const results = query.trim() ? searchSettings(query, developerMode) : null;

  const choose = (section: SettingsPageId | "changelog", focusId?: string) => {
    setPickerOpen(false);
    setQuery("");
    if (section === "changelog") openChangelog();
    else {
      setExpandedGroup(SETTINGS_GROUPS.find(group => group.sections.includes(section))?.id ?? null);
      onChange(section, focusId);
    }
  };
  const sectionButton = (section: SettingsPageId, match?: SettingsSearchEntry) => {
    const focusId = match?.focusId;
    const active = current === section && !focusId;
    const title = match?.title ?? SETTINGS_SECTIONS[section].title;
    const key = focusId ? `${section}.${focusId}` : section;
    return <MaterialButton key={key} materialKey={`settings.navigation.${key}`} type="button"
      className={`settings-nav-button${active ? " is-active" : ""}`}
      aria-label={focusId ? title : undefined}
      aria-current={active ? "page" : undefined} onClick={() => choose(section, focusId)}>
      {focusId ? <span className="settings-search-result-label">
        <span>{title}</span><small>{SETTINGS_SECTIONS[section].title}</small>
      </span> : <span>{title}</span>}
    </MaterialButton>;
  };
  const search = <input className="settings-search-field" type="search" value={query}
    aria-label="Поиск по настройкам" placeholder="Найти настройку" maxLength={120}
    onChange={event => {
      setQuery(event.target.value);
      setCollapsedResults([]);
    }} />;
  const contents = (picker: boolean) => results?.length === 0
    ? <p className="settings-search-empty" role="status">Ничего не найдено. Попробуйте другое название.</p>
    : <>
    {SETTINGS_GROUPS.map(group => {
      const items = group.sections
        .filter(section => section !== "events" || developerMode)
        .flatMap(section => results
          ? results.filter(match => match.section === section).map(match => sectionButton(section, match))
          : [sectionButton(section)]);
      if (!items.length) return null;

      const Icon = icons[group.icon];
      const open = picker || (results ? !collapsedResults.includes(group.id) : expandedGroup === group.id);
      const id = `settings-nav-${picker ? "picker" : "desktop"}-${group.id}`;
      const toggleGroup = () => {
        if (results) {
          setCollapsedResults(groups => open ? [...groups, group.id] : groups.filter(id => id !== group.id));
        } else {
          setExpandedGroup(open ? null : group.id);
        }
      };
      return <div className={`settings-nav-group${group.id === activeGroup ? " is-active" : ""}`} key={group.id}>
        {picker ? <h3 className="settings-picker-group-title"><Icon size={18} aria-hidden="true" />{group.label}</h3> : <MaterialButton materialKey={`settings.group.${group.id}`} className="settings-nav-group-button"
          aria-expanded={open} aria-controls={id} onClick={toggleGroup}>
          <Icon size={20} aria-hidden="true" /><span>{group.label}</span><IconInterfaceChevronDown size={15} className="settings-nav-chevron" aria-hidden="true" />
        </MaterialButton>}
        <NavigationDisclosure id={id} open={open}>{items}</NavigationDisclosure>
      </div>;
    })}
    {(!results || results.some(match => match.section === "about")) && <MaterialButton materialKey="settings.about" className={`settings-nav-direct${current === "about" ? " is-active" : ""}`}
      aria-current={current === "about" ? "page" : undefined} onClick={() => choose("about")}>
      <IconInterfaceBookOpen size={20} aria-hidden="true" /><span>О приложении</span>
    </MaterialButton>}
    {results?.filter(match => match.section === "changelog").map(match =>
      <MaterialButton key={match.section} materialKey="settings.search.changelog" className="settings-nav-direct" onClick={() => choose("changelog")}>
        <IconInterfaceBookOpen size={20} aria-hidden="true" /><span>{match.title}</span>
      </MaterialButton>
    )}
  </>;

  return <>
    <div className="settings-navigation">
      <div className="settings-search">{search}</div>
      <nav className="settings-navigation-scroll" ref={scrollRef} aria-label="Разделы настроек">{contents(false)}</nav>
    </div>
    <div className="settings-navigation-compact">
      <MaterialButton materialKey="settings.open-picker" className="secondary settings-picker-button"
        aria-label={`Выбрать раздел настроек: ${SETTINGS_SECTIONS[current].title}`} aria-haspopup="dialog" onClick={() => setPickerOpen(true)}>
        <span>{SETTINGS_SECTIONS[current].title}</span><IconInterfaceChevronDown size={16} aria-hidden="true" />
      </MaterialButton>
    </div>
    <AppDialog open={pickerOpen} title="Разделы настроек" icon={<IconComputerScreenCurve size={20} aria-hidden="true" />} onClose={() => setPickerOpen(false)} variant="info" size="wide" className="settings-picker-dialog">
      <div className="settings-search">{search}</div>
      <nav aria-label="Выбор раздела настроек">{contents(true)}</nav>
    </AppDialog>
  </>;
}
