create table datasets (id integer primary key, key text not null unique);
create table jobs (id integer primary key, key text not null unique, name text not null);
create table dashboards (id integer primary key, key text not null unique, name text not null);
create table runs (id integer primary key, key text not null unique, status text not null, started_at_ms integer not null);
create table reads (
  id integer primary key,
  from_id integer not null references jobs (id),
  to_id integer not null references datasets (id)
);
create table writes (
  id integer primary key,
  from_id integer not null references jobs (id),
  to_id integer not null references datasets (id)
);
create table uses (
  id integer primary key,
  from_id integer not null references dashboards (id),
  to_id integer not null references datasets (id)
);
create table executes (
  id integer primary key,
  from_id integer not null references runs (id),
  to_id integer not null references jobs (id)
);
