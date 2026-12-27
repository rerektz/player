// Unowned legacy data stays in the guest profile. Never guess its owner.
let owner: string | null = null;
let revision = 0;

export const accountId = () => owner;
export const accountRevision = () => revision;
export const accountKey = (key: string) => owner ? key + ':' + owner : key;

export function selectAccount(id: string | null) {
  if (id === owner) return;
  owner = id;
  revision++;
}
