create type public.team_role as enum ('owner', 'member');
create table public.teams (id uuid primary key default gen_random_uuid(), name text not null, created_at timestamptz default now());
create table public.team_members (
  team_id uuid references public.teams on delete cascade,
  user_id uuid references auth.users on delete cascade,
  role public.team_role not null default 'member',
  primary key (team_id, user_id)
);
alter table public.teams enable row level security;
alter table public.team_members enable row level security;

create or replace function public.is_team_member(_team_id uuid) returns boolean
language sql security definer set search_path = '' stable as $$
  select exists (select 1 from public.team_members where team_id = _team_id and user_id = (select auth.uid()));
$$;
create or replace function public.has_team_role(_team_id uuid, _role public.team_role) returns boolean
language sql security definer set search_path = '' stable as $$
  select exists (select 1 from public.team_members where team_id = _team_id and user_id = (select auth.uid()) and role = _role);
$$;

create policy "members read team" on public.teams for select to authenticated using (public.is_team_member(id));
create policy "owners update team" on public.teams for update to authenticated using (public.has_team_role(id, 'owner')) with check (public.has_team_role(id, 'owner'));
create policy "create team" on public.teams for insert to authenticated with check (true);
create policy "members read members" on public.team_members for select to authenticated using (public.is_team_member(team_id));
create policy "owners manage members" on public.team_members for all to authenticated using (public.has_team_role(team_id, 'owner')) with check (public.has_team_role(team_id, 'owner'));
create policy "leave team" on public.team_members for delete to authenticated using (user_id = (select auth.uid()));

create table public.projects (id uuid primary key default gen_random_uuid(), team_id uuid not null references public.teams, name text, created_at timestamptz default now());
alter table public.projects enable row level security;
create policy "team crud projects" on public.projects for all to authenticated using (public.is_team_member(team_id)) with check (public.is_team_member(team_id));

create table public.invitations (id uuid primary key, team_id uuid references public.teams, email text not null, token text);
alter table public.invitations enable row level security;
create policy "invitee reads" on public.invitations for select to authenticated using (email = (select auth.jwt() ->> 'email'));
create policy "owners manage invites" on public.invitations for all to authenticated using (public.has_team_role(team_id, 'owner'));

create table public.customers (id uuid references auth.users not null primary key, stripe_customer_id text);
alter table public.customers enable row level security;

create table public.products (id text primary key, active boolean, name text);
alter table public.products enable row level security;
create policy "Allow public read-only access." on public.products for select using (true);

create table public.subscriptions (id text primary key, user_id uuid references auth.users not null, status text);
alter table public.subscriptions enable row level security;
create policy "Can only view own subs data." on public.subscriptions for select using (auth.uid() = user_id);

create table public.users (id uuid references auth.users not null primary key, full_name text, avatar_url text);
alter table public.users enable row level security;
create policy "Can view own user data." on public.users for select using (auth.uid() = id);
create policy "Can update own user data." on public.users for update using (auth.uid() = id);
create function public.handle_new_user() returns trigger as $$
begin
  insert into public.users (id, full_name, avatar_url)
  values (new.id, new.raw_user_meta_data->>'full_name', new.raw_user_meta_data->>'avatar_url');
  return new;
end;
$$ language plpgsql security definer;
create trigger on_auth_user_created after insert on auth.users for each row execute procedure public.handle_new_user();
drop publication if exists supabase_realtime;
create publication supabase_realtime for table public.products;
