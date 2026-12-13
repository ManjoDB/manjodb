create table users (id integer primary key autoincrement, name text not null, age integer);
create table companies (id integer primary key, name text not null);
create table knows (
  id integer primary key,
  from_id integer not null references users (id),
  to_id integer not null references users (id),
  since integer
);
create table works_at (
  id integer primary key,
  from_id integer not null references users (id),
  to_id integer not null references companies (id),
  role text not null
);
-- Inserting a false value fails, which rolls the transaction back.
create table require_true (ok boolean not null check (ok));
