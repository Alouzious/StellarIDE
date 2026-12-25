const pages = {
  about: {
    title: 'About StellarIDE',
    description:
      'StellarIDE is an open-source, browser-based development environment for building Soroban smart contracts on Stellar.',
    sections: [
      {
        title: 'Build on Stellar',
        paragraphs: [
          'Write Rust contracts, compile and test them, deploy to Stellar networks, and review contracts with Scout. StellarIDE also includes project collaboration, GitHub integration, and step-by-step documentation.',
        ],
      },
      {
        title: 'Open source',
        paragraphs: [
          'StellarIDE is developed in the open. Explore the source code, report an issue, or contribute on GitHub.',
        ],
        links: [
          {
            label: 'StellarIDE on GitHub',
            href: 'https://github.com/Alouzious/StellarIDE',
          },
        ],
      },
    ],
  },
  changelog: {
    title: 'Changelog',
    description:
      'Follow StellarIDE development and see what has changed in the project.',
    sections: [
      {
        title: 'Project updates',
        paragraphs: [
          'Release notes and the complete commit history are maintained in the StellarIDE GitHub repository.',
        ],
        links: [
          {
            label: 'GitHub releases',
            href: 'https://github.com/Alouzious/StellarIDE/releases',
          },
          {
            label: 'Commit history',
            href: 'https://github.com/Alouzious/StellarIDE/commits/main',
          },
        ],
      },
    ],
  },
  privacy: {
    title: 'Privacy Policy',
    description:
      'This page summarizes information that StellarIDE may process when you use a hosted instance of the service.',
    sections: [
      {
        title: 'Information used to provide the service',
        paragraphs: [
          'Depending on the features you use, StellarIDE may process your account email, password hash, projects and files, collaboration data, and connected-provider information. Passwords are hashed before they are stored.',
          'If you connect GitHub, StellarIDE stores an access token to provide the GitHub features you request. If you use AI features, the relevant prompt and context you submit are sent to Groq to generate a response.',
        ],
      },
      {
        title: 'Service providers',
        paragraphs: [
          'StellarIDE uses Vercel Analytics on the website. GitHub, Google, and Groq may process information when you choose to use their integrations or services; their own privacy policies apply to that processing.',
        ],
      },
      {
        title: 'Self-hosted instances',
        paragraphs: [
          'If you use a self-hosted instance, its operator controls how information is handled. Contact that operator with privacy questions about that instance.',
        ],
      },
      {
        title: 'Questions',
        paragraphs: [
          'For questions about the public StellarIDE project, contact the maintainers through the project repository.',
        ],
        links: [
          {
            label: 'StellarIDE GitHub repository',
            href: 'https://github.com/Alouzious/StellarIDE',
          },
        ],
      },
    ],
  },
  terms: {
    title: 'Terms of Service',
    description:
      'By using StellarIDE, you agree to use the service responsibly and understand the limits of the development tools it provides.',
    sections: [
      {
        title: 'Your account and content',
        paragraphs: [
          'Keep your account credentials secure. You are responsible for the code, project content, and other material you submit, and must have the rights needed to use it with StellarIDE.',
        ],
      },
      {
        title: 'Development tools and integrations',
        paragraphs: [
          'StellarIDE, including AI suggestions, compiler output, and audit results, is provided as a development aid and may be incomplete or incorrect. Review and test your code independently before relying on it.',
          'You are responsible for checking contract code, network selection, wallet details, and transaction parameters before deployment. Blockchain transactions may be irreversible. Third-party integrations are also subject to their providers’ terms.',
        ],
      },
      {
        title: 'Availability',
        paragraphs: [
          'The service is provided “as is” and may change or become unavailable. To the extent permitted by applicable law, no warranties are made about its availability, accuracy, or fitness for a particular purpose.',
        ],
      },
    ],
  },
}

export default function InfoPage({ page }) {
  const content = pages[page]

  return (
    <div className="max-w-4xl mx-auto px-4 sm:px-6 lg:px-8 py-16">
      <header className="mb-10">
        <h1 className="text-3xl sm:text-4xl font-bold text-stellar-heading">{content.title}</h1>
        <p className="mt-4 text-stellar-muted leading-relaxed">{content.description}</p>
      </header>
      <div className="space-y-8">
        {content.sections.map((section) => (
          <section key={section.title}>
            <h2 className="text-xl font-semibold text-stellar-heading mb-3">{section.title}</h2>
            {section.paragraphs.map((paragraph) => (
              <p key={paragraph} className="text-stellar-muted leading-relaxed mb-3">
                {paragraph}
              </p>
            ))}
            {section.links && (
              <ul className="space-y-2">
                {section.links.map((link) => (
                  <li key={link.href}>
                    <a
                      href={link.href}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="text-stellar-accent hover:underline"
                    >
                      {link.label}
                    </a>
                  </li>
                ))}
              </ul>
            )}
          </section>
        ))}
      </div>
    </div>
  )
}
