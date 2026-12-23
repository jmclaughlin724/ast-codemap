export interface CargoMetadataSchema {
  packages: CargoMetadataPackage[];
  [k: string]: unknown;
}
export interface CargoMetadataPackage {
  edition: string;
  manifest_path: string;
  name: string;
  rust_version?: string | null;
  [k: string]: unknown;
}
