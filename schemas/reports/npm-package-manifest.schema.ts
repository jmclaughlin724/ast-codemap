export interface NpmPackageManifestSchema {
  bin?:
    | string
    | {
        [k: string]: string;
      };
  claudeCodeVersion?: string;
  dependencies?: {
    [k: string]: string;
  };
  devDependencies?: {
    [k: string]: string;
  };
  name?: string;
  peerDependencies?: {
    [k: string]: string;
  };
  peerDependenciesMeta?: {
    [k: string]: {
      optional?: boolean;
      [k: string]: unknown;
    };
  };
  scripts?: {
    [k: string]: string;
  };
  version?: string;
  [k: string]: unknown;
}
