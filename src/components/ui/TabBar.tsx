import React from 'react';
import { LucideIcon } from 'lucide-react';

export interface TabItem<T extends string = string> {
  id: T;
  label: string;
  icon: LucideIcon;
  badge?: number | string | null;
}

interface TabBarProps<T extends string> {
  tabs: TabItem<T>[];
  activeTab: T;
  onTabChange: (tabId: T) => void;
  rightAction?: React.ReactNode;
}

export default function TabBar<T extends string>({
  tabs,
  activeTab,
  onTabChange,
  rightAction,
}: TabBarProps<T>) {
  return (
    <div className="flex items-center justify-between gap-2 shrink-0 max-w-full">
      <div
        role="tablist"
        className="flex flex-nowrap items-center gap-1 bg-card p-1 rounded-full border border-line overflow-x-auto max-w-full custom-scrollbar"
      >
        {tabs.map((tab) => {
          const Icon = tab.icon;
          const isActive = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={isActive}
              onClick={() => onTabChange(tab.id)}
              className={`flex items-center gap-1.5 px-3.5 h-8 rounded-full text-[13px] font-semibold whitespace-nowrap shrink-0 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary ${
                isActive ? 'bg-heading text-background' : 'text-dim hover:text-heading hover:bg-muted'
              }`}
            >
              <Icon size={14} strokeWidth={1.75} className="shrink-0" />
              <span>{tab.label}</span>
              {tab.badge !== undefined && tab.badge !== null && (
                <span className="ml-0.5 text-[10px] px-1.5 py-0.2 rounded-full bg-primary-soft text-primary font-bold tnum">
                  {tab.badge}
                </span>
              )}
            </button>
          );
        })}
      </div>
      {rightAction && <div className="shrink-0">{rightAction}</div>}
    </div>
  );
}
