export interface CargoLockSchema {
  package: CargoLockPackage[];
  [k: string]: unknown;
}
export interface CargoLockPackage {
  name: string;
  version: string;
  [k: string]: unknown;
}
