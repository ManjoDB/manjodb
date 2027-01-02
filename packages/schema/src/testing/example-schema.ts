import {
  boolean,
  choice,
  defineSchema,
  float,
  int,
  largeInt,
  node,
  optional,
  relationship,
  string,
} from '../index.ts';

export const Team = node('Team', { key: string({ unique: true }), name: string() });

export const Service = node(
  'Service',
  {
    key: string({ unique: true }),
    level: choice(['low', 'high'], { index: true }),
    tier: optional(int()),
    requests: optional(largeInt()),
    weight: optional(float()),
    isPublic: boolean(),
  },
  { allowOtherProperties: true },
);

export const Owns = relationship('OWNS', { from: Team, to: [Service, Team] }, {});

export const DependsOn = relationship(
  'DEPENDS_ON',
  { from: Service, to: Service },
  { since: optional(int()) },
);

export default defineSchema({ nodes: [Team, Service], relationships: [Owns, DependsOn] });
