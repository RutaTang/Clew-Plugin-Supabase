create extension if not exists vector with schema extensions;
create table documents (
  id bigserial primary key,
  owner uuid references auth.users default auth.uid(),
  content text,
  embedding extensions.vector(1536)
);
alter table documents enable row level security;
create policy "owner all" on documents for all using (auth.uid() = owner) with check (auth.uid() = owner);
create or replace function match_documents (query_embedding extensions.vector(1536), match_count int default 5)
returns table (id bigint, content text, similarity float)
language sql stable
as $$
  select id, content, 1 - (embedding <=> query_embedding) as similarity
  from documents order by embedding <=> query_embedding limit match_count;
$$;
create table jobs (id bigint generated always as identity primary key, status text default 'queued', payload jsonb);
alter table jobs enable row level security;
revoke all on table jobs from anon, authenticated;
