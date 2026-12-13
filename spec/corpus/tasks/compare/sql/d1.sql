create table services (id integer primary key, key text not null unique, name text not null, tier integer);
create table teams (id integer primary key, key text not null unique, name text not null);
create table depends_on (
  id integer primary key,
  from_id integer not null references services (id),
  to_id integer not null references services (id),
  environment text not null,
  source text not null,
  observed_at_ms integer not null
);
create table owns (
  id integer primary key,
  from_id integer not null references teams (id),
  to_id integer not null references services (id)
);
