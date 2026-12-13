## Worked examples

**List the names of the users who have no recorded age.**

```mql
find p: User
where p.age is missing
show p.name
```

**For the company whose ID is `id`, list each employee's name and role.**

```mql
find company: Company
where company._id = $id
follow company through job: WORKS_AT from person: User
show person.name, job.role
```

**Remove the relationship whose ID is `id`.**

```mql
write
  edge e: KNOWS by _id = $id
  remove edge e
end
```
