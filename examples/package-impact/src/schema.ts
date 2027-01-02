import { choice, defineSchema, node, relationship, string } from '@manjodb/schema';

export const PackageNode = node('Package', {
  /** Different for every package and version, such as `npm:zod@4.6.7`. */
  key: string({ unique: true }),
  name: string(),
  version: string(),
  /** Where it comes from. `ours` are the packages of this project itself. */
  registry: choice(['npm', 'cargo', 'ours']),
});

export const DependsOn = relationship('DEPENDS_ON', { from: PackageNode, to: PackageNode }, {});

export default defineSchema({ nodes: [PackageNode], relationships: [DependsOn] });
